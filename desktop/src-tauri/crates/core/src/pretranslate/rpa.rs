use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::ZlibDecoder;

use crate::fs_guard::no_links;
use crate::packs::ArchiveLayout;

#[path = "rpyc.rs"]
pub(crate) mod rpyc;
use crate::{CoreError, CoreResult};

/// 限制索引压缩体积、解压体积、单文件体积与总提取体积，防止恶意或损坏 RPA 耗尽内存。
const MAX_RPA_INDEX_COMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RPA_INDEX_RAW_BYTES: u64 = 128 * 1024 * 1024;
const MAX_SINGLE_RPY_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOTAL_RPY_BYTES: usize = 128 * 1024 * 1024;
const MAX_PICKLE_OPS: usize = 8_000_000;
const MAX_PICKLE_STACK: usize = 16_384;
/// Arena 对象节点、嵌套深度与总字节分配预算，阻断 DUP+TUPLE 指数内存炸弹和深度栈溢出。
const MAX_PICKLE_NODES: usize = 2_000_000;
const MAX_PICKLE_DEPTH: u16 = 64;
const MAX_PICKLE_ALLOC_BYTES: usize = 128 * 1024 * 1024;
const MAX_RPA_HEADER_LINE_BYTES: usize = 256;

#[derive(Debug, Clone)]
pub struct RpaScriptFile {
    pub relative_path: String,
    pub content: String,
}

#[derive(Debug, Clone, Default)]
pub struct RpaScanResult {
    pub rpy_files: Vec<RpaScriptFile>,
    pub rpyc_count: usize,
    pub compiled_scripts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SafeGlobal {
    CodecsEncode,
    Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NodeId(usize);

#[derive(Debug)]
enum PickleNode {
    None,
    Int(i128),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<NodeId>),
    Tuple(Vec<NodeId>),
    Dict(Vec<(NodeId, NodeId)>),
    Global(SafeGlobal),
    // Compiled-script mode only. Symbols and constructors are inert data, never loaded or called.
    Symbol(String, String),
    Object {
        class: NodeId,
        args: NodeId,
        state: Option<NodeId>,
    },
}

struct PickleArena {
    nodes: Vec<PickleNode>,
    depths: Vec<u16>,
    alloc_bytes: usize,
}

impl PickleArena {
    fn new() -> Self {
        Self {
            nodes: Vec::with_capacity(256),
            depths: Vec::with_capacity(256),
            alloc_bytes: 0,
        }
    }

    fn charge_bytes(&mut self, bytes: usize) -> CoreResult<()> {
        self.alloc_bytes = self.alloc_bytes.saturating_add(bytes);
        if self.alloc_bytes > MAX_PICKLE_ALLOC_BYTES {
            return Err(CoreError::user("RPA 索引对象内存占用超过安全上限，已拒绝解析。"));
        }
        Ok(())
    }

    fn alloc(&mut self, node: PickleNode, depth: u16, extra_bytes: usize) -> CoreResult<NodeId> {
        if depth > MAX_PICKLE_DEPTH {
            return Err(CoreError::user("RPA 索引对象嵌套层级过深，已拒绝解析。"));
        }
        if self.nodes.len() >= MAX_PICKLE_NODES {
            return Err(CoreError::user("RPA 索引对象数量超过安全上限，已拒绝解析。"));
        }
        self.charge_bytes(std::mem::size_of::<PickleNode>().saturating_add(extra_bytes))?;
        let id = NodeId(self.nodes.len());
        self.nodes.push(node);
        self.depths.push(depth);
        Ok(id)
    }

    fn depth(&self, id: NodeId) -> u16 {
        self.depths[id.0]
    }

    fn get(&self, id: NodeId) -> &PickleNode {
        &self.nodes[id.0]
    }

    fn get_mut(&mut self, id: NodeId) -> &mut PickleNode {
        &mut self.nodes[id.0]
    }

    fn as_string_lossy(&self, id: NodeId) -> Option<String> {
        match self.get(id) {
            PickleNode::Str(s) => Some(s.clone()),
            PickleNode::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }

    fn as_u64(&self, id: NodeId) -> Option<u64> {
        match self.get(id) {
            PickleNode::Int(v) if *v >= 0 => u64::try_from(*v).ok(),
            _ => None,
        }
    }

    fn as_bytes(&self, id: NodeId) -> Option<Vec<u8>> {
        match self.get(id) {
            PickleNode::Bytes(b) => Some(b.clone()),
            PickleNode::Str(s) => {
                // Python 2 / RPA-3.0 prefix 常以 Latin-1 单字节编码存放在字符串里。
                if s.chars().all(|c| (c as u32) <= 0xFF) {
                    Some(s.chars().map(|c| c as u8).collect())
                } else {
                    Some(s.as_bytes().to_vec())
                }
            }
            PickleNode::None => Some(Vec::new()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum StackItem {
    Val(NodeId),
    Mark,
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

fn encode_str_with_encoding(s: &str, encoding: &str) -> CoreResult<Vec<u8>> {
    if matches!(
        encoding,
        "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1"
    ) {
        let mut out = Vec::with_capacity(s.chars().count());
        for ch in s.chars() {
            let code = ch as u32;
            if code > 0xFF {
                return Err(CoreError::user("RPA 索引 latin1 字节前缀越界。"));
            }
            out.push(code as u8);
        }
        Ok(out)
    } else {
        Ok(s.as_bytes().to_vec())
    }
}

fn apply_safe_reduce(
    arena: &mut PickleArena,
    func: SafeGlobal,
    args: &[NodeId],
) -> CoreResult<NodeId> {
    match func {
        SafeGlobal::CodecsEncode => {
            if args.len() != 2 {
                return Err(CoreError::user("RPA 索引 _codecs.encode 参数个数无效。"));
            }
            let encoding = arena
                .as_string_lossy(args[1])
                .unwrap_or_default()
                .to_ascii_lowercase();
            let bytes = match arena.get(args[0]) {
                PickleNode::Bytes(b) => b.clone(),
                PickleNode::Str(s) => encode_str_with_encoding(s, &encoding)?,
                _ => return Err(CoreError::user("RPA 索引 _codecs.encode 参数类型无效。")),
            };
            let len = bytes.len();
            arena.alloc(PickleNode::Bytes(bytes), 0, len)
        }
        SafeGlobal::Bytes => {
            if args.is_empty() {
                return arena.alloc(PickleNode::Bytes(Vec::new()), 0, 0);
            }
            let encoding = args
                .get(1)
                .and_then(|&id| arena.as_string_lossy(id))
                .unwrap_or_default()
                .to_ascii_lowercase();
            let bytes = match arena.get(args[0]) {
                PickleNode::Bytes(b) => b.clone(),
                PickleNode::Str(s) => encode_str_with_encoding(s, &encoding)?,
                PickleNode::List(items) | PickleNode::Tuple(items) => {
                    let ids = items.clone();
                    let mut out = Vec::with_capacity(ids.len());
                    for item_id in ids {
                        let v = arena
                            .as_u64(item_id)
                            .and_then(|n| u8::try_from(n).ok())
                            .ok_or_else(|| CoreError::user("RPA 索引 bytes 列表元素无效。"))?;
                        out.push(v);
                    }
                    out
                }
                _ => return Err(CoreError::user("RPA 索引 bytes 构造参数无效。")),
            };
            let len = bytes.len();
            arena.alloc(PickleNode::Bytes(bytes), 0, len)
        }
    }
}

fn read_global(arena: &mut PickleArena, module: &str, name: &str, ast: bool) -> CoreResult<NodeId> {
    if module.len().saturating_add(name.len()) > 512 {
        return Err(CoreError::user("Pickle 类型名过长。"));
    }
    if ast
        && (module.starts_with("renpy.")
            || module == "store"
            || module.starts_with("store.")
            || (module == "collections" && matches!(name, "OrderedDict" | "defaultdict"))
            || (matches!(module, "builtins" | "__builtin__")
                && matches!(name, "list" | "dict" | "tuple" | "set" | "frozenset")))
    {
        arena.alloc(
            PickleNode::Symbol(module.into(), name.into()),
            0,
            module.len() + name.len(),
        )
    } else {
        arena.alloc(PickleNode::Global(resolve_safe_global(module, name)?), 0, 0)
    }
}

fn ast_object(arena: &mut PickleArena, class: NodeId, args: NodeId) -> CoreResult<NodeId> {
    let PickleNode::Symbol(module, name) = arena.get(class) else {
        return Err(CoreError::user("RPYC 节点类型无效。"));
    };
    if !matches!(arena.get(args), PickleNode::Tuple(_)) {
        return Err(CoreError::user("RPYC 构造参数无效。"));
    }
    let obj = match (module.as_str(), name.as_str()) {
        ("collections", "defaultdict" | "OrderedDict")
        | ("builtins" | "__builtin__", "dict")
        | ("renpy.revertable" | "renpy.python", "RevertableDict") => PickleNode::Dict(Vec::new()),
        ("renpy.revertable" | "renpy.python", "RevertableList") => PickleNode::List(Vec::new()),
        _ => PickleNode::Object {
            class,
            args,
            state: None,
        },
    };
    arena.alloc(obj, 1, 0)
}

fn pop_val(stack: &mut Vec<StackItem>, err_msg: &str) -> CoreResult<NodeId> {
    match stack.pop() {
        Some(StackItem::Val(id)) => Ok(id),
        _ => Err(CoreError::user(err_msg)),
    }
}

fn pop_to_mark(stack: &mut Vec<StackItem>) -> CoreResult<Vec<NodeId>> {
    let mut items = Vec::new();
    while let Some(v) = stack.pop() {
        match v {
            StackItem::Mark => {
                items.reverse();
                return Ok(items);
            }
            StackItem::Val(id) => items.push(id),
        }
    }
    Err(CoreError::user("RPA 索引 Pickle 缺少 Mark 边界。"))
}

/// 按 Python `raw-unicode-escape` 规范解码 Protocol 0 的 `V` (UNICODE) 行：
/// 非转义字节直接按 Latin-1（0x00..=0xFF）映射为 Unicode 码位，保留原始字节前缀（如 UTF-8 BOM）。
fn decode_raw_unicode_escape(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && i + 1 < raw.len() {
            match raw[i + 1] {
                b'u' if i + 6 <= raw.len() => {
                    if let Ok(hex) = std::str::from_utf8(&raw[i + 2..i + 6])
                        && let Ok(code) = u32::from_str_radix(hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
                b'U' if i + 10 <= raw.len() => {
                    if let Ok(hex) = std::str::from_utf8(&raw[i + 2..i + 10])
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
        out.push(char::from(raw[i]));
        i += 1;
    }
    out
}

/// 解码 Protocol 0 `S` (STRING) 字节串字面量，完整支持 `\n` / `\r` / `\t` / `\'` / `\"` / `\xHH` / 八进制转义。
fn decode_pickle_quoted_bytes(raw: &[u8]) -> Vec<u8> {
    let trimmed = if raw.len() >= 2
        && ((raw[0] == b'\'' && raw[raw.len() - 1] == b'\'')
            || (raw[0] == b'"' && raw[raw.len() - 1] == b'"'))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    let mut out = Vec::with_capacity(trimmed.len());
    let mut i = 0;
    while i < trimmed.len() {
        if trimmed[i] == b'\\' && i + 1 < trimmed.len() {
            match trimmed[i + 1] {
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                b'\'' => {
                    out.push(b'\'');
                    i += 2;
                    continue;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                    continue;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                    continue;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                    continue;
                }
                b'a' => {
                    out.push(0x07);
                    i += 2;
                    continue;
                }
                b'b' => {
                    out.push(0x08);
                    i += 2;
                    continue;
                }
                b'f' => {
                    out.push(0x0c);
                    i += 2;
                    continue;
                }
                b'v' => {
                    out.push(0x0b);
                    i += 2;
                    continue;
                }
                b'x' if i + 4 <= trimmed.len() => {
                    if let Ok(hex) = std::str::from_utf8(&trimmed[i + 2..i + 4])
                        && let Ok(val) = u8::from_str_radix(hex, 16)
                    {
                        out.push(val);
                        i += 4;
                        continue;
                    }
                }
                b'0'..=b'7' => {
                    let mut val = (trimmed[i + 1] - b'0') as u16;
                    let mut step = 2;
                    while step < 4 && i + step < trimmed.len() {
                        let b = trimmed[i + step];
                        if (b'0'..=b'7').contains(&b) {
                            val = (val << 3) | ((b - b'0') as u16);
                            step += 1;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xFF) as u8);
                    i += step;
                    continue;
                }
                _ => {}
            }
        }
        out.push(trimmed[i]);
        i += 1;
    }
    out
}

/// 仅支持 RPA-3.0 索引所需的安全 Pickle 子集解析器（基于 Arena 引用模型）：
/// - 拒绝一切未放行的全局对象
/// - DUP/PUT/GET 仅复制索引，消除指数级内存炸弹并完整保留可变容器别名语义
/// - 显式限制操作数、栈深、嵌套深度、节点数与总字节分配预算，消除递归栈溢出
fn load_safe_pickle(data: &[u8]) -> CoreResult<(PickleArena, NodeId)> {
    parse_pickle(data, false)
}

fn parse_pickle(data: &[u8], ast: bool) -> CoreResult<(PickleArena, NodeId)> {
    let mut reader = PickleReader::new(data);
    let mut arena = PickleArena::new();
    let mut stack: Vec<StackItem> = Vec::with_capacity(64);
    let mut memo: HashMap<u32, NodeId> = HashMap::new();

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
                let root = pop_val(&mut stack, "RPA 索引 Pickle 返回空结果。")?;
                return Ok((arena, root));
            }
            // MARK
            b'(' => stack.push(StackItem::Mark),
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
                let top = *stack
                    .last()
                    .ok_or_else(|| CoreError::user("RPA 索引栈下溢。"))?;
                stack.push(top);
            }
            // NONE
            b'N' => {
                let id = arena.alloc(PickleNode::None, 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // NEWTRUE / NEWFALSE
            0x88 => {
                let id = arena.alloc(PickleNode::Int(1), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            0x89 => {
                let id = arena.alloc(PickleNode::Int(0), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // INT
            b'I' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引整数编码无效。"))?;
                let val: i128 = line
                    .trim()
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引整数格式无效。"))?;
                let id = arena.alloc(PickleNode::Int(val), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // BININT
            b'J' => {
                let id = arena.alloc(PickleNode::Int(i128::from(reader.read_i32_le()?)), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // BININT1
            b'K' => {
                let id = arena.alloc(PickleNode::Int(i128::from(reader.read_u8()?)), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // BININT2
            b'M' => {
                let id = arena.alloc(PickleNode::Int(i128::from(reader.read_u16_le()?)), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // LONG
            b'L' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引长整数编码无效。"))?;
                let cleaned = line.trim().trim_end_matches(['L', 'l']);
                let val: i128 = cleaned
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引长整数格式无效。"))?;
                let id = arena.alloc(PickleNode::Int(val), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // LONG1
            0x8a => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                let id = arena.alloc(PickleNode::Int(decode_twos_complement_le(bytes)?), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // LONG4
            0x8b => {
                let n = reader.read_i32_le()?;
                if n < 0 {
                    return Err(CoreError::user("RPA 索引长整数长度为负。"));
                }
                let bytes = reader.read_exact(n as usize)?;
                let id = arena.alloc(PickleNode::Int(decode_twos_complement_le(bytes)?), 0, 0)?;
                stack.push(StackItem::Val(id));
            }
            // STRING
            b'S' => {
                let line = reader.read_line()?;
                let decoded = decode_pickle_quoted_bytes(line);
                let len = decoded.len();
                let id = arena.alloc(PickleNode::Bytes(decoded), 0, len)?;
                stack.push(StackItem::Val(id));
            }
            // BINSTRING
            b'T' => {
                let n = reader.read_i32_le()?;
                if n < 0 {
                    return Err(CoreError::user("RPA 索引字符串长度为负。"));
                }
                let bytes = reader.read_exact(n as usize)?;
                let id = arena.alloc(PickleNode::Bytes(bytes.to_vec()), 0, bytes.len())?;
                stack.push(StackItem::Val(id));
            }
            // SHORT_BINSTRING
            b'U' => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                let id = arena.alloc(PickleNode::Bytes(bytes.to_vec()), 0, bytes.len())?;
                stack.push(StackItem::Val(id));
            }
            // UNICODE
            b'V' => {
                let line = reader.read_line()?;
                let s = decode_raw_unicode_escape(line);
                let len = s.len();
                let id = arena.alloc(PickleNode::Str(s), 0, len)?;
                stack.push(StackItem::Val(id));
            }
            // BINUNICODE
            b'X' => {
                let n = reader.read_u32_le()? as usize;
                let bytes = reader.read_exact(n)?;
                let s = String::from_utf8_lossy(bytes).into_owned();
                let len = s.len();
                let id = arena.alloc(PickleNode::Str(s), 0, len)?;
                stack.push(StackItem::Val(id));
            }
            // SHORT_BINUNICODE
            0x8c => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                let s = String::from_utf8_lossy(bytes).into_owned();
                let len = s.len();
                let id = arena.alloc(PickleNode::Str(s), 0, len)?;
                stack.push(StackItem::Val(id));
            }
            // BINUNICODE8
            0x8d => {
                let n = usize::try_from(reader.read_u64_le()?)
                    .map_err(|_| CoreError::user("RPA 索引字符串长度越界。"))?;
                let bytes = reader.read_exact(n)?;
                let s = String::from_utf8_lossy(bytes).into_owned();
                let len = s.len();
                let id = arena.alloc(PickleNode::Str(s), 0, len)?;
                stack.push(StackItem::Val(id));
            }
            // BINBYTES
            b'B' => {
                let n = reader.read_u32_le()? as usize;
                let bytes = reader.read_exact(n)?;
                let id = arena.alloc(PickleNode::Bytes(bytes.to_vec()), 0, bytes.len())?;
                stack.push(StackItem::Val(id));
            }
            // SHORT_BINBYTES
            b'C' => {
                let n = usize::from(reader.read_u8()?);
                let bytes = reader.read_exact(n)?;
                let id = arena.alloc(PickleNode::Bytes(bytes.to_vec()), 0, bytes.len())?;
                stack.push(StackItem::Val(id));
            }
            // BINBYTES8 / BYTEARRAY8
            0x8e | 0x96 => {
                let n = usize::try_from(reader.read_u64_le()?)
                    .map_err(|_| CoreError::user("RPA 索引字节长度越界。"))?;
                let bytes = reader.read_exact(n)?;
                let id = arena.alloc(PickleNode::Bytes(bytes.to_vec()), 0, bytes.len())?;
                stack.push(StackItem::Val(id));
            }
            // EMPTY_LIST
            b']' => {
                let id = arena.alloc(PickleNode::List(Vec::new()), 1, 0)?;
                stack.push(StackItem::Val(id));
            }
            // LIST
            b'l' => {
                let items = pop_to_mark(&mut stack)?;
                let depth = items
                    .iter()
                    .map(|&id| arena.depth(id))
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                let extra = items.len().saturating_mul(std::mem::size_of::<NodeId>());
                let id = arena.alloc(PickleNode::List(items), depth, extra)?;
                stack.push(StackItem::Val(id));
            }
            // APPEND
            b'a' => {
                let val = pop_val(&mut stack, "RPA 索引 APPEND 缺少元素。")?;
                let Some(&StackItem::Val(list_id)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 APPEND 目标不是列表。"));
                };
                let new_depth = arena.depth(val).saturating_add(1);
                if new_depth > MAX_PICKLE_DEPTH {
                    return Err(CoreError::user("RPA 索引列表嵌套层级过深，已拒绝解析。"));
                }
                arena.charge_bytes(std::mem::size_of::<NodeId>())?;
                if arena.depths[list_id.0] < new_depth {
                    arena.depths[list_id.0] = new_depth;
                }
                match arena.get_mut(list_id) {
                    PickleNode::List(list) => list.push(val),
                    _ => return Err(CoreError::user("RPA 索引 APPEND 目标不是列表。")),
                }
            }
            // APPENDS
            b'e' => {
                let items = pop_to_mark(&mut stack)?;
                let Some(&StackItem::Val(list_id)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 APPENDS 目标不是列表。"));
                };
                let max_child = items.iter().map(|&id| arena.depth(id)).max().unwrap_or(0);
                let new_depth = max_child.saturating_add(1);
                if new_depth > MAX_PICKLE_DEPTH {
                    return Err(CoreError::user("RPA 索引列表嵌套层级过深，已拒绝解析。"));
                }
                arena.charge_bytes(items.len().saturating_mul(std::mem::size_of::<NodeId>()))?;
                if arena.depths[list_id.0] < new_depth {
                    arena.depths[list_id.0] = new_depth;
                }
                match arena.get_mut(list_id) {
                    PickleNode::List(list) => list.extend(items),
                    _ => return Err(CoreError::user("RPA 索引 APPENDS 目标不是列表。")),
                }
            }
            // EMPTY_TUPLE
            b')' => {
                let id = arena.alloc(PickleNode::Tuple(Vec::new()), 1, 0)?;
                stack.push(StackItem::Val(id));
            }
            // TUPLE
            b't' => {
                let items = pop_to_mark(&mut stack)?;
                let depth = items
                    .iter()
                    .map(|&id| arena.depth(id))
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                let extra = items.len().saturating_mul(std::mem::size_of::<NodeId>());
                let id = arena.alloc(PickleNode::Tuple(items), depth, extra)?;
                stack.push(StackItem::Val(id));
            }
            // TUPLE1
            0x85 => {
                let a = pop_val(&mut stack, "RPA 索引 TUPLE1 栈下溢。")?;
                let depth = arena.depth(a).saturating_add(1);
                let id = arena.alloc(PickleNode::Tuple(vec![a]), depth, std::mem::size_of::<NodeId>())?;
                stack.push(StackItem::Val(id));
            }
            // TUPLE2
            0x86 => {
                let b = pop_val(&mut stack, "RPA 索引 TUPLE2 栈下溢。")?;
                let a = pop_val(&mut stack, "RPA 索引 TUPLE2 栈下溢。")?;
                let depth = arena.depth(a).max(arena.depth(b)).saturating_add(1);
                let id = arena.alloc(
                    PickleNode::Tuple(vec![a, b]),
                    depth,
                    2 * std::mem::size_of::<NodeId>(),
                )?;
                stack.push(StackItem::Val(id));
            }
            // TUPLE3
            0x87 => {
                let c = pop_val(&mut stack, "RPA 索引 TUPLE3 栈下溢。")?;
                let b = pop_val(&mut stack, "RPA 索引 TUPLE3 栈下溢。")?;
                let a = pop_val(&mut stack, "RPA 索引 TUPLE3 栈下溢。")?;
                let depth = arena
                    .depth(a)
                    .max(arena.depth(b))
                    .max(arena.depth(c))
                    .saturating_add(1);
                let id = arena.alloc(
                    PickleNode::Tuple(vec![a, b, c]),
                    depth,
                    3 * std::mem::size_of::<NodeId>(),
                )?;
                stack.push(StackItem::Val(id));
            }
            // EMPTY_DICT
            b'}' => {
                let id = arena.alloc(PickleNode::Dict(Vec::new()), 1, 0)?;
                stack.push(StackItem::Val(id));
            }
            // DICT
            b'd' => {
                let items = pop_to_mark(&mut stack)?;
                if items.len() % 2 != 0 {
                    return Err(CoreError::user("RPA 索引字典键值不配对。"));
                }
                let depth = items
                    .iter()
                    .map(|&id| arena.depth(id))
                    .max()
                    .unwrap_or(0)
                    .saturating_add(1);
                let mut pairs = Vec::with_capacity(items.len() / 2);
                let mut iter = items.into_iter();
                while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                    pairs.push((k, v));
                }
                let extra = pairs
                    .len()
                    .saturating_mul(std::mem::size_of::<(NodeId, NodeId)>());
                let id = arena.alloc(PickleNode::Dict(pairs), depth, extra)?;
                stack.push(StackItem::Val(id));
            }
            // SETITEM
            b's' => {
                let v = pop_val(&mut stack, "RPA 索引 SETITEM 缺少值。")?;
                let k = pop_val(&mut stack, "RPA 索引 SETITEM 缺少键。")?;
                let Some(&StackItem::Val(dict_id)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 SETITEM 目标不是字典。"));
                };
                let new_depth = arena.depth(k).max(arena.depth(v)).saturating_add(1);
                if new_depth > MAX_PICKLE_DEPTH {
                    return Err(CoreError::user("RPA 索引字典嵌套层级过深，已拒绝解析。"));
                }
                arena.charge_bytes(std::mem::size_of::<(NodeId, NodeId)>())?;
                if arena.depths[dict_id.0] < new_depth {
                    arena.depths[dict_id.0] = new_depth;
                }
                match arena.get_mut(dict_id) {
                    PickleNode::Dict(pairs) => pairs.push((k, v)),
                    _ => return Err(CoreError::user("RPA 索引 SETITEM 目标不是字典。")),
                }
            }
            // SETITEMS
            b'u' => {
                let items = pop_to_mark(&mut stack)?;
                if items.len() % 2 != 0 {
                    return Err(CoreError::user("RPA 索引 SETITEMS 键值不配对。"));
                }
                let Some(&StackItem::Val(dict_id)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 SETITEMS 目标不是字典。"));
                };
                let max_child = items.iter().map(|&id| arena.depth(id)).max().unwrap_or(0);
                let new_depth = max_child.saturating_add(1);
                if new_depth > MAX_PICKLE_DEPTH {
                    return Err(CoreError::user("RPA 索引字典嵌套层级过深，已拒绝解析。"));
                }
                arena.charge_bytes(
                    (items.len() / 2).saturating_mul(std::mem::size_of::<(NodeId, NodeId)>()),
                )?;
                if arena.depths[dict_id.0] < new_depth {
                    arena.depths[dict_id.0] = new_depth;
                }
                match arena.get_mut(dict_id) {
                    PickleNode::Dict(pairs) => {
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
                let Some(&StackItem::Val(top)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 PUT 栈为空。"));
                };
                memo.insert(idx, top);
            }
            b'q' => {
                let idx = u32::from(reader.read_u8()?);
                let Some(&StackItem::Val(top)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 BINPUT 栈为空。"));
                };
                memo.insert(idx, top);
            }
            b'r' => {
                let idx = reader.read_u32_le()?;
                let Some(&StackItem::Val(top)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 LONG_BINPUT 栈为空。"));
                };
                memo.insert(idx, top);
            }
            0x94 => {
                let Some(&StackItem::Val(top)) = stack.last() else {
                    return Err(CoreError::user("RPA 索引 MEMOIZE 栈为空。"));
                };
                // 按 Python pickle 规范使用当前 memo.len() 作为新键。
                let idx = u32::try_from(memo.len())
                    .map_err(|_| CoreError::user("RPA 索引 Memo 容量超限。"))?;
                memo.insert(idx, top);
            }
            // GET / BINGET / LONG_BINGET
            b'g' => {
                let line = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 GET 键无效。"))?;
                let idx: u32 = line
                    .trim()
                    .parse()
                    .map_err(|_| CoreError::user("RPA 索引 GET 键无效。"))?;
                let &val = memo
                    .get(&idx)
                    .ok_or_else(|| CoreError::user("RPA 索引引用了不存在的 Memo 项。"))?;
                stack.push(StackItem::Val(val));
            }
            b'h' => {
                let idx = u32::from(reader.read_u8()?);
                let &val = memo
                    .get(&idx)
                    .ok_or_else(|| CoreError::user("RPA 索引引用了不存在的 Memo 项。"))?;
                stack.push(StackItem::Val(val));
            }
            b'j' => {
                let idx = reader.read_u32_le()?;
                let &val = memo
                    .get(&idx)
                    .ok_or_else(|| CoreError::user("RPA 索引引用了不存在的 Memo 项。"))?;
                stack.push(StackItem::Val(val));
            }
            // GLOBAL
            b'c' => {
                let module = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 GLOBAL 模块名无效。"))?;
                let name = std::str::from_utf8(reader.read_line()?)
                    .map_err(|_| CoreError::user("RPA 索引 GLOBAL 符号名无效。"))?;
                let id = read_global(&mut arena, module.trim(), name.trim(), ast)?;
                stack.push(StackItem::Val(id));
            }
            // STACK_GLOBAL
            0x93 => {
                let name_id = pop_val(&mut stack, "RPA 索引 STACK_GLOBAL 符号名无效。")?;
                let module_id = pop_val(&mut stack, "RPA 索引 STACK_GLOBAL 模块名无效。")?;
                // Symbol references may point at arbitrary memoized strings. Bound both names before copying.
                let part = |id| match arena.get(id) {
                    PickleNode::Str(s) if s.len() <= 512 => Some(s.as_str()),
                    PickleNode::Bytes(b) if b.len() <= 512 => std::str::from_utf8(b).ok(),
                    _ => None,
                };
                let name = part(name_id).ok_or_else(|| CoreError::user("Pickle 符号名无效。"))?.trim().to_owned();
                let module = part(module_id).ok_or_else(|| CoreError::user("Pickle 模块名无效。"))?.trim().to_owned();
                let id = read_global(&mut arena, &module, &name, ast)?;
                stack.push(StackItem::Val(id));
            }
            0x81 if ast => {
                let args = pop_val(&mut stack, "RPYC 缺少构造参数。")?;
                let class = pop_val(&mut stack, "RPYC 缺少节点类型。")?;
                let id = ast_object(&mut arena, class, args)?;
                stack.push(StackItem::Val(id));
            }
            b'b' if ast => {
                let state_id = pop_val(&mut stack, "RPYC 缺少状态。")?;
                let Some(&StackItem::Val(id)) = stack.last() else {
                    return Err(CoreError::user("RPYC 缺少状态节点。"));
                };
                match arena.get_mut(id) {
                    PickleNode::Object { state, .. } => *state = Some(state_id),
                    PickleNode::Dict(_) | PickleNode::List(_) => {}
                    _ => return Err(CoreError::user("RPYC 状态目标无效。")),
                }
            }
            // Sets are never invoked, only traversed as data.
            0x8f if ast => {
                let id = arena.alloc(PickleNode::List(Vec::new()), 1, 0)?;
                stack.push(StackItem::Val(id));
            }
            0x90 | 0x91 if ast => {
                let items = pop_to_mark(&mut stack)?;
                let size = items.len() * std::mem::size_of::<NodeId>();
                if op == 0x91 {
                    let id = arena.alloc(PickleNode::Tuple(items), 1, size)?;
                    stack.push(StackItem::Val(id));
                } else {
                    let Some(&StackItem::Val(id)) = stack.last() else {
                        return Err(CoreError::user("RPYC 集合目标无效。"));
                    };
                    arena.charge_bytes(size)?;
                    let PickleNode::List(list) = arena.get_mut(id) else {
                        return Err(CoreError::user("RPYC 集合无效。"));
                    };
                    list.extend(items);
                }
            }
            // REDUCE
            b'R' => {
                let args_id = pop_val(&mut stack, "RPA 索引 REDUCE 缺少参数。")?;
                let func_id = pop_val(&mut stack, "RPA 索引 REDUCE 缺少函数。")?;
                if ast && matches!(arena.get(func_id), PickleNode::Symbol(..)) {
                    let id = ast_object(&mut arena, func_id, args_id)?;
                    stack.push(StackItem::Val(id));
                    continue;
                }
                let &PickleNode::Global(func) = arena.get(func_id) else {
                    return Err(CoreError::user("RPA 索引 REDUCE 目标不受允许。"));
                };
                let args = match arena.get(args_id) {
                    PickleNode::Tuple(items) => items.clone(),
                    _ => return Err(CoreError::user("RPA 索引 REDUCE 参数不是元组。")),
                };
                let out = apply_safe_reduce(&mut arena, func, &args)?;
                stack.push(StackItem::Val(out));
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

struct ParsedRpaIndex {
    file: File,
    file_len: u64,
    header_key: u64,
    arena: PickleArena,
    root_id: NodeId,
}

fn open_rpa_index(archive_path: &Path) -> CoreResult<ParsedRpaIndex> {
    no_links(archive_path)?;
    let mut file = File::open(archive_path)?;
    let file_len = file.metadata()?.len();

    let mut header_line = Vec::with_capacity(64);
    {
        let mut reader = BufReader::new((&mut file).take(MAX_RPA_HEADER_LINE_BYTES as u64));
        reader.read_until(b'\n', &mut header_line)?;
    }
    let header_str = std::str::from_utf8(&header_line)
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
    // 按 Ren'Py 官方 loader 规范把头部所有十六进制子密钥依次异或合成最终密钥。
    let mut header_key = 0u64;
    for key_part in &parts[2..] {
        let subkey = u64::from_str_radix(key_part, 16)
            .map_err(|_| CoreError::user("RPA-3.0 索引密钥无效。"))?;
        header_key ^= subkey;
    }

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

    let (arena, root_id) = load_safe_pickle(&raw_index)?;
    if !matches!(arena.get(root_id), PickleNode::Dict(_)) {
        return Err(CoreError::user("RPA-3.0 索引根节点不是字典。"));
    }
    Ok(ParsedRpaIndex {
        file,
        file_len,
        header_key,
        arena,
        root_id,
    })
}

fn read_segments(file: &mut File, file_len: u64, header_key: u64, arena: &PickleArena,
    segs_id: NodeId, rel_path: &str, limit: usize) -> CoreResult<Vec<u8>> {
        let segs = match arena.get(segs_id) {
            PickleNode::List(l) | PickleNode::Tuple(l) => l,
            _ => return Err(CoreError::user("RPA 条目段结构无效。")),
        };

        let mut content_bytes = Vec::new();
        for &seg_id in segs {
            let fields = match arena.get(seg_id) {
                PickleNode::Tuple(t) | PickleNode::List(t) => t,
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
            let raw_offset = arena
                .as_u64(fields[0])
                .ok_or_else(|| CoreError::user(format!("RPA 条目偏移量无效：{rel_path}")))?;
            let raw_length = arena
                .as_u64(fields[1])
                .ok_or_else(|| CoreError::user(format!("RPA 条目长度无效：{rel_path}")))?;
            let offset = raw_offset ^ header_key;
            let length = raw_length ^ header_key;

            if fields.len() >= 3
                && let Some(prefix) = arena.as_bytes(fields[2])
            {
                if content_bytes.len().saturating_add(prefix.len()) > limit {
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
            if content_bytes.len().saturating_add(len_usize) > limit {
                return Err(CoreError::user(format!(
                    "RPA 内脚本超过单文件体积上限：{rel_path}"
                )));
            }

            let start_pos = content_bytes.len();
            content_bytes.resize(start_pos + len_usize, 0);
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut content_bytes[start_pos..])?;
        }

    Ok(content_bytes)
}

/// 归档内的相对路径列表，以及可读取的 options 文件名与原始内容。
pub type DetectionClues = (Vec<String>, Vec<(String, Vec<u8>)>);

/// 识别只读取索引与短 options 文件，绝不执行游戏脚本。
pub fn detection_clues(path: &Path) -> CoreResult<DetectionClues> {
    detection_clues_with_layouts(path, &[])
}

pub(crate) fn detection_clues_with_layouts(
    path: &Path, layouts: &[ArchiveLayout],
) -> CoreResult<DetectionClues> {
    let ParsedRpaIndex { mut file, file_len, header_key, arena, root_id } = open_rpa_index(path)?;
    // 尚未识别游戏时只尝试头标记唯一对应的布局，冲突时保留标准读取与文件名证据。
    const MAX_OPTIONS_BYTES: usize = 512 * 1024;
    let mut candidates = layouts.iter().filter(|l| u64::from(l.header_xor) == header_key)
        .map(|l| u64::from(l.index_xor));
    let alternate = candidates.next().filter(|key| *key != header_key && candidates.all(|k| k == *key));
    let PickleNode::Dict(entries) = arena.get(root_id) else { return Err(CoreError::user("RPA 索引无效。")); };
    let mut names = Vec::new();
    let mut options = Vec::new();
    for &(key, segs) in entries {
        let Some(raw) = arena.as_string_lossy(key) else { continue };
        let Ok(name) = normalize_archive_rel_path(&raw) else { continue };
        let lower = name.to_ascii_lowercase();
        if matches!(lower.as_str(), "options.rpy" | "options.rpyc") && options.len() < 2
            && let Some(bytes) = std::iter::once(header_key).chain(alternate).find_map(|key| {
                read_segments(&mut file, file_len, key, &arena, segs, &name, MAX_OPTIONS_BYTES).ok()
            }) {
            options.push((lower, bytes));
        }
        names.push(name);
    }
    Ok((names, options))
}

/// 仅读取 RPA-3.0 封包索引中的相对路径列表，不读取任何条目内容（用于快速识别游戏特征）。
pub fn list_rpa_entry_names(archive_path: &Path) -> CoreResult<Vec<String>> {
    let parsed = open_rpa_index(archive_path)?;
    let PickleNode::Dict(entries) = parsed.arena.get(parsed.root_id) else {
        return Err(CoreError::user("RPA-3.0 索引根节点不是字典。"));
    };
    let mut names = Vec::with_capacity(entries.len());
    for &(key_id, _) in entries {
        let Some(raw_name) = parsed.arena.as_string_lossy(key_id) else {
            continue;
        };
        if let Ok(rel_path) = normalize_archive_rel_path(&raw_name) {
            names.push(rel_path);
        }
    }
    Ok(names)
}

/// 只读扫描 RPA-3.0 封包中的 `.rpy` 文本并统计 `.rpyc` 数量；不向磁盘写入任何文件。
pub fn read_rpa_scripts(archive_path: &Path) -> CoreResult<RpaScanResult> {
    read_rpa_scripts_with_layout(archive_path, &[])
}

fn segment_key(header: u64, layouts: &[ArchiveLayout]) -> u64 {
    layouts
        .iter()
        .find(|layout| u64::from(layout.header_xor) == header)
        .map_or(header, |layout| u64::from(layout.index_xor))
}

pub fn read_rpa_scripts_with_layout(
    archive_path: &Path,
    layouts: &[ArchiveLayout],
) -> CoreResult<RpaScanResult> {
    let ParsedRpaIndex {
        mut file,
        file_len,
        header_key,
        arena,
        root_id,
    } = open_rpa_index(archive_path)?;
    let PickleNode::Dict(entries) = arena.get(root_id) else {
        return Err(CoreError::user("RPA-3.0 索引根节点不是字典。"));
    };

    let header_key = segment_key(header_key, layouts);
    let mut result = RpaScanResult::default();
    let mut total_extracted_bytes = 0usize;

    for &(key_id, segs_id) in entries {
        let Some(raw_name) = arena.as_string_lossy(key_id) else {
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
            result.compiled_scripts.push(rel_path);
            result.rpyc_count += 1;
            continue;
        }
        if !lower.ends_with(".rpy") {
            continue;
        }

        let content_bytes = read_segments(&mut file, file_len, header_key, &arena, segs_id, &rel_path, MAX_SINGLE_RPY_BYTES)?;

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

/// Read only winning bytecode entries, retaining the same segment bounds as plaintext.
pub(crate) fn visit_compiled(
    archive: &Path,
    layouts: &[ArchiveLayout],
    wanted: &std::collections::HashSet<String>,
    mut visit: impl FnMut(String, CoreResult<Vec<u8>>),
) -> CoreResult<()> {
    let ParsedRpaIndex {
        mut file,
        file_len,
        header_key,
        arena,
        root_id,
    } = open_rpa_index(archive)?;
    let key = segment_key(header_key, layouts);
    let PickleNode::Dict(entries) = arena.get(root_id) else {
        return Err(CoreError::user("RPA 索引无效。"));
    };
    let mut budget = MAX_TOTAL_RPY_BYTES;
    for &(path, segs) in entries {
        let Some(raw) = arena.as_string_lossy(path) else {
            continue;
        };
        let Ok(rel) = normalize_archive_rel_path(&raw) else {
            continue;
        };
        if !wanted.contains(&rel.to_ascii_lowercase()) {
            continue;
        }
        let bytes = read_segments(
            &mut file,
            file_len,
            key,
            &arena,
            segs,
            &rel,
            MAX_SINGLE_RPY_BYTES.min(budget),
        );
        if let Ok(ref data) = bytes {
            budget -= data.len();
        }
        visit(rel, bytes);
    }
    Ok(())
}
