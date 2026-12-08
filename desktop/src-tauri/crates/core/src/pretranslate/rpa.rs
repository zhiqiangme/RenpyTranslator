use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::ZlibDecoder;

use crate::fs_guard::no_links;
use crate::{CoreError, CoreResult};

/// 限制索引压缩体积、解压体积、单文件体积与总提取体积，防止恶意或损坏 RPA 耗尽内存。
const MAX_RPA_INDEX_COMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RPA_INDEX_RAW_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SINGLE_RPY_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_RPY_BYTES: usize = 128 * 1024 * 1024;
const MAX_PICKLE_OPS: usize = 8_000_000;
const MAX_PICKLE_STACK: usize = 16_384;

#[derive(Debug, Clone)]
pub struct RpaScriptFile {
    pub relative_path: String,
    pub content: String,
}

#[derive(Debug, Clone, Default)]
pub struct RpaScanResult {
    pub rpy_files: Vec<RpaScriptFile>,
    pub rpyc_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SafeGlobal {
    CodecsEncode,
    Bytes,
}

#[derive(Debug, Clone)]
enum PickleVal {
    None,
    Int(i128),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<PickleVal>),
    Tuple(Vec<PickleVal>),
    Dict(Vec<(PickleVal, PickleVal)>),
    Global(SafeGlobal),
    Mark,
}

impl PickleVal {
    fn into_string_lossy(self) -> Option<String> {
        match self {
            PickleVal::Str(s) => Some(s),
            PickleVal::Bytes(b) => Some(String::from_utf8_lossy(&b).into_owned()),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            PickleVal::Int(v) if *v >= 0 => u64::try_from(*v).ok(),
            _ => None,
        }
    }

    fn into_bytes(self) -> Option<Vec<u8>> {
        match self {
            PickleVal::Bytes(b) => Some(b),
            PickleVal::Str(s) => Some(s.into_bytes()),
            PickleVal::None => Some(Vec::new()),
            _ => None,
        }
    }
}

struct PickleReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> PickleReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> CoreResult<u8> {
        if self.pos >= self.data.len() {
            return Err(CoreError::user("RPA 索引数据不完整。"));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_exact(&mut self, n: usize) -> CoreResult<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| CoreError::user("RPA 索引长度越界。"))?;
        if end > self.data.len() {
            return Err(CoreError::user("RPA 索引数据不完整。"));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u16_le(&mut self) -> CoreResult<u16> {
        let b = self.read_exact(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_i32_le(&mut self) -> CoreResult<i32> {
        let b = self.read_exact(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u32_le(&mut self) -> CoreResult<u32> {
        let b = self.read_exact(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64_le(&mut self) -> CoreResult<u64> {
        let b = self.read_exact(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_line(&mut self) -> CoreResult<&'a [u8]> {
        let start = self.pos;
        while self.pos < self.data.len() {
            if self.data[self.pos] == b'\n' {
                let line = &self.data[start..self.pos];
                self.pos += 1;
                return Ok(line.strip_suffix(b"\r").unwrap_or(line));
            }
            self.pos += 1;
        }
        Err(CoreError::user("RPA 索引缺少行终止符。"))
    }
}

fn decode_twos_complement_le(bytes: &[u8]) -> CoreResult<i128> {
    if bytes.is_empty() {
        return Ok(0);
    }
    if bytes.len() > 16 {
        return Err(CoreError::user("RPA 索引整数超出支持范围。"));
    }
    let negative = (bytes[bytes.len() - 1] & 0x80) != 0;
    let mut buf = if negative { [0xFFu8; 16] } else { [0u8; 16] };
    buf[..bytes.len()].copy_from_slice(bytes);
    Ok(i128::from_le_bytes(buf))
}

fn resolve_safe_global(module: &str, name: &str) -> CoreResult<SafeGlobal> {
    match (module, name) {
        ("_codecs", "encode") => Ok(SafeGlobal::CodecsEncode),
        ("builtins", "bytes") | ("__builtin__", "bytes") => Ok(SafeGlobal::Bytes),
        _ => Err(CoreError::user(format!(
            "RPA 索引包含不允许的对象：{module}.{name}"
        ))),
    }
}

fn apply_safe_reduce(func: SafeGlobal, args: Vec<PickleVal>) -> CoreResult<PickleVal> {
    match func {
        SafeGlobal::CodecsEncode => {
            if args.len() != 2 {
                return Err(CoreError::user("RPA 索引 _codecs.encode 参数个数无效。"));
            }
            let encoding = args[1]
                .clone()
                .into_string_lossy()
                .unwrap_or_default()
                .to_ascii_lowercase();
            match &args[0] {
                PickleVal::Bytes(b) => Ok(PickleVal::Bytes(b.clone())),
                PickleVal::Str(s) => {
                    if matches!(encoding.as_str(), "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1")
                    {
                        let mut out = Vec::with_capacity(s.chars().count());
                        for ch in s.chars() {
                            let code = ch as u32;
                            if code > 0xFF {
                                return Err(CoreError::user("RPA 索引 latin1 字节前缀越界。"));
                            }
                            out.push(code as u8);
                        }
                        Ok(PickleVal::Bytes(out))
                    } else {
                        Ok(PickleVal::Bytes(s.as_bytes().to_vec()))
                    }
                }
                _ => Err(CoreError::user("RPA 索引 _codecs.encode 参数类型无效。")),
            }
        }
        SafeGlobal::Bytes => {
            if args.is_empty() {
                return Ok(PickleVal::Bytes(Vec::new()));
            }
            match &args[0] {
                PickleVal::Bytes(b) => Ok(PickleVal::Bytes(b.clone())),
                PickleVal::Str(s) => Ok(PickleVal::Bytes(s.as_bytes().to_vec())),
                PickleVal::List(items) | PickleVal::Tuple(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        let v = item
                            .as_u64()
                            .and_then(|n| u8::try_from(n).ok())
                            .ok_or_else(|| CoreError::user("RPA 索引 bytes 列表元素无效。"))?;
                        out.push(v);
                    }
                    Ok(PickleVal::Bytes(out))
                }
                _ => Err(CoreError::user("RPA 索引 bytes 构造参数无效。")),
            }
        }
    }
}

fn pop_to_mark(stack: &mut Vec<PickleVal>) -> CoreResult<Vec<PickleVal>> {
    let mut items = Vec::new();
    while let Some(v) = stack.pop() {
        if matches!(v, PickleVal::Mark) {
            items.reverse();
            return Ok(items);
        }
        items.push(v);
    }
    Err(CoreError::user("RPA 索引 Pickle 缺少 Mark 边界。"))
}

fn decode_raw_unicode_escape(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'u' if i + 6 <= bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 6])
                        && let Ok(code) = u32::from_str_radix(hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
                b'U' if i + 10 <= bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 10])
                        && let Ok(code) = u32::from_str_radix(hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                        i += 10;
                        continue;
                    }
                }
                b'\\' => {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        let ch = s[i..].chars().next().unwrap_or('\u{FFFD}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_pickle_quoted_string(raw: &[u8]) -> String {
    let trimmed = if raw.len() >= 2
        && ((raw[0] == b'\'' && raw[raw.len() - 1] == b'\'')
            || (raw[0] == b'"' && raw[raw.len() - 1] == b'"'))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    decode_raw_unicode_escape(trimmed)
}

/// 仅支持 RPA-3.0 索引所需的安全 Pickle 子集解析器，拒绝一切未放行的全局对象。
fn load_safe_pickle(data: &[u8]) -> CoreResult<PickleVal> {
    let mut reader = PickleReader::new(data);
    let mut stack: Vec<PickleVal> = Vec::with_capacity(64);
    let mut memo: HashMap<u32, PickleVal> = HashMap::new();
    let mut next_memo_id: u32 = 0;

    for _ in 0..MAX_PICKLE_OPS {
        if stack.len() > MAX_PICKLE_STACK {
            return Err(CoreError::user("RPA 索引嵌套层级过深，已拒绝解析。"));
        }
        let op = reader.read_u8()?;
        match op {
            // PROTO
            0x80 => {
                let ver = reader.read_u8()?;
                if ver > 5 {
                    return Err(CoreError::user(format!("不支持的 Pickle 协议版本：{ver}")));
                }
            }
            // FRAME
            0x95 => {
                let _ = reader.read_u64_le()?;
            }
            // STOP
            b'.' => {
                return stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 Pickle 返回空结果。"));
            }
            // MARK
            b'(' => stack.push(PickleVal::Mark),
            // POP
            b'0' => {
                stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引栈下溢。"))?;
            }
            // POP_MARK
            b'1' => {
                let _ = pop_to_mark(&mut stack)?;
            }
            // DUP
            b'2' => {
                let top = stack
                    .last()
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引栈下溢。"))?;
                stack.push(top);
            }
            // NONE
            b'N' => stack.push(PickleVal::None),
            // NEWTRUE / NEWFALSE
            0x88 => stack.push(PickleVal::Int(1)),
            0x89 => stack.push(PickleVal::Int(0)),
            // INT
            b'I' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引整数编码无效。"))?;
                let val: i128 = line
                    .trim()
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引整数格式无效。"))?;
                stack.push(PickleVal::Int(val));
            }
            // BININT
            b'J' => stack.push(PickleVal::Int(i128::from(reader.read_i32_le()?))),
            // BININT1
            b'K' => stack.push(PickleVal::Int(i128::from(reader.read_u8()?))),
            // BININT2
            b'M' => stack.push(PickleVal::Int(i128::from(reader.read_u16_le()?))),
            // LONG
            b'L' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引长整数编码无效。"))?;
                let cleaned = line.trim().trim_end_matches(['L', 'l']);
                let val: i128 = cleaned
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引长整数格式无效。"))?;
                stack.push(PickleVal::Int(val));
            }
            // LONG1
            0x8a => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Int(decode_twos_complement_le(bytes)?));
            }
            // LONG4
            0x8b => {
                let n = reader.read_i32_le()?;
                if n < 0 {
                    return Err(CoreError::user("RPA 索引长整数长度为负。"));
                }
                let bytes = reader.read_exact(n as usize)?;
                stack.push(PickleVal::Int(decode_twos_complement_le(bytes)?));
            }
            // STRING
            b'S' => {
                let line = reader.read_line()?;
                stack.push(PickleVal::Str(decode_pickle_quoted_string(line)));
            }
            // BINSTRING
            b'T' => {
                let n = reader.read_i32_le()?;
                if n < 0 {
                    return Err(CoreError::user("RPA 索引字符串长度为负。"));
                }
                let bytes = reader.read_exact(n as usize)?;
                stack.push(PickleVal::Bytes(bytes.to_vec()));
            }
            // SHORT_BINSTRING
            b'U' => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Bytes(bytes.to_vec()));
            }
            // UNICODE
            b'V' => {
                let line = reader.read_line()?;
                stack.push(PickleVal::Str(decode_raw_unicode_escape(line)));
            }
            // BINUNICODE
            b'X' => {
                let n = reader.read_u32_le()? as usize;
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Str(
                    String::from_utf8_lossy(bytes).into_owned(),
                ));
            }
            // SHORT_BINUNICODE
            0x8c => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Str(
                    String::from_utf8_lossy(bytes).into_owned(),
                ));
            }
            // BINUNICODE8
            0x8d => {
                let n = usize::try_from(reader.read_u64_le()?)
                    .map_err(|_| CoreError::user("RPA 索引字符串长度越界。"))?;
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Str(
                    String::from_utf8_lossy(bytes).into_owned(),
                ));
            }
            // BINBYTES
            b'B' => {
                let n = reader.read_u32_le()? as usize;
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Bytes(bytes.to_vec()));
            }
            // SHORT_BINBYTES
            b'C' => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Bytes(bytes.to_vec()));
            }
            // BINBYTES8 / BYTEARRAY8
            0x8e | 0x96 => {
                let n = usize::try_from(reader.read_u64_le()?)
                    .map_err(|_| CoreError::user("RPA 索引字节长度越界。"))?;
                let bytes = reader.read_exact(n)?;
                stack.push(PickleVal::Bytes(bytes.to_vec()));
            }
            // EMPTY_LIST
            b']' => stack.push(PickleVal::List(Vec::new())),
            // LIST
            b'l' => {
                let items = pop_to_mark(&mut stack)?;
                stack.push(PickleVal::List(items));
            }
            // APPEND
            b'a' => {
                let val = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 APPEND 缺少元素。"))?;
                match stack.last_mut() {
                    Some(PickleVal::List(list)) => list.push(val),
                    _ => return Err(CoreError::user("RPA 索引 APPEND 目标不是列表。")),
                }
            }
            // APPENDS
            b'e' => {
                let items = pop_to_mark(&mut stack)?;
                match stack.last_mut() {
                    Some(PickleVal::List(list)) => list.extend(items),
                    _ => return Err(CoreError::user("RPA 索引 APPENDS 目标不是列表。")),
                }
            }
            // EMPTY_TUPLE
            b')' => stack.push(PickleVal::Tuple(Vec::new())),
            // TUPLE
            b't' => {
                let items = pop_to_mark(&mut stack)?;
                stack.push(PickleVal::Tuple(items));
            }
            // TUPLE1
            0x85 => {
                let a = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 TUPLE1 栈下溢。"))?;
                stack.push(PickleVal::Tuple(vec![a]));
            }
            // TUPLE2
            0x86 => {
                let b = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 TUPLE2 栈下溢。"))?;
                let a = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 TUPLE2 栈下溢。"))?;
                stack.push(PickleVal::Tuple(vec![a, b]));
            }
            // TUPLE3
            0x87 => {
                let c = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 TUPLE3 栈下溢。"))?;
                let b = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 TUPLE3 栈下溢。"))?;
                let a = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 TUPLE3 栈下溢。"))?;
                stack.push(PickleVal::Tuple(vec![a, b, c]));
            }
            // EMPTY_DICT
            b'}' => stack.push(PickleVal::Dict(Vec::new())),
            // DICT
            b'd' => {
                let items = pop_to_mark(&mut stack)?;
                if items.len() % 2 != 0 {
                    return Err(CoreError::user("RPA 索引字典键值不配对。"));
                }
                let mut pairs = Vec::with_capacity(items.len() / 2);
                let mut iter = items.into_iter();
                while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                    pairs.push((k, v));
                }
                stack.push(PickleVal::Dict(pairs));
            }
            // SETITEM
            b's' => {
                let v = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 SETITEM 缺少值。"))?;
                let k = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 SETITEM 缺少键。"))?;
                match stack.last_mut() {
                    Some(PickleVal::Dict(pairs)) => pairs.push((k, v)),
                    _ => return Err(CoreError::user("RPA 索引 SETITEM 目标不是字典。")),
                }
            }
            // SETITEMS
            b'u' => {
                let items = pop_to_mark(&mut stack)?;
                if items.len() % 2 != 0 {
                    return Err(CoreError::user("RPA 索引 SETITEMS 键值不配对。"));
                }
                match stack.last_mut() {
                    Some(PickleVal::Dict(pairs)) => {
                        let mut iter = items.into_iter();
                        while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                            pairs.push((k, v));
                        }
                    }
                    _ => return Err(CoreError::user("RPA 索引 SETITEMS 目标不是字典。")),
                }
            }
            // PUT / BINPUT / LONG_BINPUT / MEMOIZE
            b'p' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 PUT 键无效。"))?;
                let idx: u32 = line
                    .trim()
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引 PUT 键无效。"))?;
                let top = stack
                    .last()
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引 PUT 栈为空。"))?;
                memo.insert(idx, top);
            }
            b'q' => {
                let idx = u32::from(reader.read_u8()?);
                let top = stack
                    .last()
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引 BINPUT 栈为空。"))?;
                memo.insert(idx, top);
            }
            b'r' => {
                let idx = reader.read_u32_le()?;
                let top = stack
                    .last()
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引 LONG_BINPUT 栈为空。"))?;
                memo.insert(idx, top);
            }
            0x94 => {
                let top = stack
                    .last()
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引 MEMOIZE 栈为空。"))?;
                memo.insert(next_memo_id, top);
                next_memo_id = next_memo_id.saturating_add(1);
            }
            // GET / BINGET / LONG_BINGET
            b'g' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 GET 键无效。"))?;
                let idx: u32 = line
                    .trim()
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引 GET 键无效。"))?;
                let val = memo
                    .get(&idx)
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引引用了不存在的 Memo 项。"))?;
                stack.push(val);
            }
            b'h' => {
                let idx = u32::from(reader.read_u8()?);
                let val = memo
                    .get(&idx)
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引引用了不存在的 Memo 项。"))?;
                stack.push(val);
            }
            b'j' => {
                let idx = reader.read_u32_le()?;
                let val = memo
                    .get(&idx)
                    .cloned()
                    .ok_or_else(|| CoreError::user("RPA 索引引用了不存在的 Memo 项。"))?;
                stack.push(val);
            }
            // GLOBAL
            b'c' => {
                let module = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 GLOBAL 模块名无效。"))?;
                let name = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 GLOBAL 符号名无效。"))?;
                let safe = resolve_safe_global(module.trim(), name.trim())?;
                stack.push(PickleVal::Global(safe));
            }
            // STACK_GLOBAL
            0x93 => {
                let name = stack
                    .pop()
                    .and_then(PickleVal::into_string_lossy)
                    .ok_or_else(|| CoreError::user("RPA 索引 STACK_GLOBAL 符号名无效。"))?;
                let module = stack
                    .pop()
                    .and_then(PickleVal::into_string_lossy)
                    .ok_or_else(|| CoreError::user("RPA 索引 STACK_GLOBAL 模块名无效。"))?;
                let safe = resolve_safe_global(module.trim(), name.trim())?;
                stack.push(PickleVal::Global(safe));
            }
            // REDUCE
            b'R' => {
                let args_val = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 REDUCE 缺少参数。"))?;
                let func_val = stack
                    .pop()
                    .ok_or_else(|| CoreError::user("RPA 索引 REDUCE 缺少函数。"))?;
                let PickleVal::Global(func) = func_val else {
                    return Err(CoreError::user("RPA 索引 REDUCE 目标不受允许。"));
                };
                let PickleVal::Tuple(args) = args_val else {
                    return Err(CoreError::user("RPA 索引 REDUCE 参数不是元组。"));
                };
                let out = apply_safe_reduce(func, args)?;
                stack.push(out);
            }
            other => {
                return Err(CoreError::user(format!(
                    "RPA 索引包含不受支持的 Pickle 操作码：0x{other:02X}"
                )));
            }
        }
    }

    Err(CoreError::user("RPA 索引操作数超过安全上限。"))
}

/// 校验归档内的相对路径，阻断越界路径或非法分隔符。
fn normalize_archive_rel_path(raw: &str) -> CoreResult<String> {
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains(':') {
        return Err(CoreError::user(format!("RPA 封包条目路径无效：{raw}")));
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(CoreError::user(format!("RPA 封包条目包含越界路径：{raw}")));
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return Err(CoreError::user(format!("RPA 封包条目路径无效：{raw}")));
    }
    Ok(parts.join("/"))
}

/// 只读扫描 RPA-3.0 封包中的 `.rpy` 文本并统计 `.rpyc` 数量；不向磁盘写入任何文件。
pub fn read_rpa_scripts(archive_path: &Path) -> CoreResult<RpaScanResult> {
    no_links(archive_path)?;
    let mut file = File::open(archive_path)?;
    let file_len = file.metadata()?.len();

    let mut header_buf = [0u8; 64];
    let n = file.read(&mut header_buf)?;
    let header_slice = &header_buf[..n];
    let first_line = header_slice
        .split(|&b| b == b'\n')
        .next()
        .unwrap_or(header_slice);
    let header_str = std::str::from_utf8(first_line)
        .map_err(|_| CoreError::user("RPA 文件头编码无效。"))?
        .trim();

    let parts: Vec<&str> = header_str.split_whitespace().collect();
    if parts.len() < 3 || parts[0] != "RPA-3.0" {
        return Err(CoreError::user(
            "仅支持只读解析标准 RPA-3.0 封包（当前封包版本不受支持或已加密）。",
        ));
    }
    let index_offset = u64::from_str_radix(parts[1], 16)
        .map_err(|_| CoreError::user("RPA-3.0 索引偏移量无效。"))?;
    let header_key = u64::from_str_radix(parts[2], 16)
        .map_err(|_| CoreError::user("RPA-3.0 索引密钥无效。"))?;

    if index_offset >= file_len {
        return Err(CoreError::user("RPA-3.0 索引偏移超出文件末尾。"));
    }
    let compressed_len = file_len - index_offset;
    if compressed_len > MAX_RPA_INDEX_COMPRESSED_BYTES {
        return Err(CoreError::user("RPA-3.0 索引体积超过安全上限。"));
    }

    file.seek(SeekFrom::Start(index_offset))?;
    let mut compressed = Vec::with_capacity(compressed_len as usize);
    file.read_to_end(&mut compressed)?;

    let mut decoder = ZlibDecoder::new(compressed.as_slice()).take(MAX_RPA_INDEX_RAW_BYTES + 1);
    let mut raw_index = Vec::new();
    decoder
        .read_to_end(&mut raw_index)
        .map_err(|_| CoreError::user("RPA-3.0 索引解压失败，封包可能损坏或使用了自定义格式。"))?;
    if raw_index.len() as u64 > MAX_RPA_INDEX_RAW_BYTES {
        return Err(CoreError::user("RPA-3.0 解压后索引体积超过安全上限。"));
    }

    let root = load_safe_pickle(&raw_index)?;
    let PickleVal::Dict(entries) = root else {
        return Err(CoreError::user("RPA-3.0 索引根节点不是字典。"));
    };

    let mut result = RpaScanResult::default();
    let mut total_extracted_bytes = 0usize;

    for (key_val, segs_val) in entries {
        let Some(raw_name) = key_val.into_string_lossy() else {
            continue;
        };
        let Ok(rel_path) = normalize_archive_rel_path(&raw_name) else {
            continue;
        };
        let lower = rel_path.to_ascii_lowercase();

        // 跳过 Ren'Py 译文目录与本模组脚本，避免误把译文或插件本身当成游戏原文。
        if lower.starts_with("tl/")
            || lower.starts_with("live_translator/")
            || lower.contains("/zz_live_translator")
            || lower.starts_with("zz_live_translator")
        {
            continue;
        }

        if lower.ends_with(".rpyc") {
            result.rpyc_count += 1;
            continue;
        }
        if !lower.ends_with(".rpy") {
            continue;
        }

        let segs = match segs_val {
            PickleVal::List(l) | PickleVal::Tuple(l) => l,
            _ => continue,
        };

        let mut content_bytes = Vec::new();
        for seg in segs {
            let fields = match seg {
                PickleVal::Tuple(t) | PickleVal::List(t) => t,
                _ => {
                    return Err(CoreError::user(format!(
                        "RPA 条目段结构无效：{rel_path}"
                    )));
                }
            };
            if fields.len() < 2 {
                return Err(CoreError::user(format!(
                    "RPA 条目段缺少偏移或长度：{rel_path}"
                )));
            }
            let raw_offset = fields[0]
                .as_u64()
                .ok_or_else(|| CoreError::user(format!("RPA 条目偏移量无效：{rel_path}")))?;
            let raw_length = fields[1]
                .as_u64()
                .ok_or_else(|| CoreError::user(format!("RPA 条目长度无效：{rel_path}")))?;
            let offset = raw_offset ^ header_key;
            let length = raw_length ^ header_key;

            if fields.len() >= 3
                && let Some(prefix) = fields[2].clone().into_bytes()
            {
                if content_bytes.len().saturating_add(prefix.len()) > MAX_SINGLE_RPY_BYTES {
                    return Err(CoreError::user(format!(
                        "RPA 内脚本超过单文件体积上限：{rel_path}"
                    )));
                }
                content_bytes.extend_from_slice(&prefix);
            }

            let len_usize = usize::try_from(length)
                .map_err(|_| CoreError::user(format!("RPA 条目长度越界：{rel_path}")))?;
            if offset.checked_add(length).is_none_or(|end| end > file_len) {
                return Err(CoreError::user(format!(
                    "RPA 条目超出封包边界（可能使用了自定义密钥）：{rel_path}"
                )));
            }
            if content_bytes.len().saturating_add(len_usize) > MAX_SINGLE_RPY_BYTES {
                return Err(CoreError::user(format!(
                    "RPA 内脚本超过单文件体积上限：{rel_path}"
                )));
            }

            let start_pos = content_bytes.len();
            content_bytes.resize(start_pos + len_usize, 0);
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut content_bytes[start_pos..])?;
        }

        total_extracted_bytes = total_extracted_bytes.saturating_add(content_bytes.len());
        if total_extracted_bytes > MAX_TOTAL_RPY_BYTES {
            return Err(CoreError::user("RPA 提取的脚本总大小超过安全上限。"));
        }

        let decoded = String::from_utf8_lossy(&content_bytes);
        let text = decoded.strip_prefix('\u{feff}').unwrap_or(&decoded).to_string();
        result.rpy_files.push(RpaScriptFile {
            relative_path: rel_path,
            content: text,
        });
    }

    result
        .rpy_files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(result)
}
