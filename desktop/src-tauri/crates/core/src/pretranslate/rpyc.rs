//! Read the original statement tree from a compiled Ren'Py script. Neither Python
//! nor a game-supplied class, reducer or callback is imported or executed.
use super::{CoreError, CoreResult, NodeId, PickleArena, PickleNode, parse_pickle};
use crate::pretranslate::extractor::decode_python_string_literal;
use flate2::read::ZlibDecoder;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

const MAX_RAW: usize = 32 * 1024 * 1024;
const MAX_VISITS: usize = 2_000_000;

#[derive(Debug, Default)]
pub(crate) struct TextTree {
    pub rows: Vec<Row>,
    pub display_vars: HashSet<String>,
    pub assignments: Vec<(String, String, usize)>,
    pub characters: HashMap<String, String>,
    bytes: usize,
    work: usize,
    overflow: bool,
}

impl TextTree {
    // Memoized Pickle strings may be referenced by many statements. Charge before copying, not after.
    fn reserve(&mut self, n: usize) -> bool {
        self.bytes = self.bytes.saturating_add(n.saturating_add(128));
        if self.bytes > MAX_RAW {
            self.overflow = true;
        }
        !self.overflow
    }
    fn inspect(&mut self, n: usize) -> bool {
        self.work = self.work.saturating_add(n);
        if self.work > MAX_RAW * 8 {
            self.overflow = true;
        }
        !self.overflow
    }
    fn assignment(&mut self, key: &str, source: String, line: usize) {
        if self.reserve(key.len() + source.len()) {
            self.assignments.push((key.into(), source, line));
        }
    }
}

#[derive(Debug)]
pub(crate) struct Row {
    pub source: String,
    pub kind: &'static str,
    pub speaker: String,
    pub line: usize,
    pub label: String,
}

fn script_slot(data: &[u8]) -> CoreResult<&[u8]> {
    if !data.starts_with(b"RENPY RPC2") {
        return Ok(data);
    } // Older games store zlib directly.
    let mut first = None;
    for i in 0..16 {
        let offset = 10 + i * 12;
        let r = data
            .get(offset..offset + 12)
            .ok_or_else(|| CoreError::user("RPYC 槽表不完整。"))?;
        let num = |i| u32::from_le_bytes(r[i..i + 4].try_into().unwrap()) as usize;
        let (id, pos, len) = (num(0), num(4), num(8));
        if id == 0 {
            let (p, n): (usize, usize) =
                first.ok_or_else(|| CoreError::user("RPYC 缺少原始语法树槽。"))?;
            if p < offset + 12 || n == 0 {
                break;
            }
            return data
                .get(p..p.saturating_add(n))
                .ok_or_else(|| CoreError::user("RPYC 语法树槽越界。"));
        }
        if id == 1 && first.replace((pos, len)).is_some() {
            break;
        }
    }
    Err(CoreError::user("RPYC 槽表无效。"))
}

impl PickleArena {
    fn seq(&self, id: NodeId) -> &[NodeId] {
        match self.get(id) {
            PickleNode::List(v) | PickleNode::Tuple(v) => v,
            _ => &[],
        }
    }
    fn str_ref(&self, id: NodeId) -> Option<&str> {
        match self.get(id) {
            PickleNode::Str(s) => Some(s),
            PickleNode::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }
    fn symbol(&self, class: NodeId) -> (&str, &str) {
        match self.get(class) {
            PickleNode::Symbol(m, n) => (m, n),
            _ => ("", ""),
        }
    }
    fn expr(&self, id: NodeId) -> Option<&str> {
        if let PickleNode::Object { class, args, .. } = self.get(id)
            && self.symbol(*class).1 == "PyExpr"
        {
            return self.seq(*args).first().and_then(|i| self.str_ref(*i));
        }
        self.str_ref(id)
    }
    fn pairs(&self, id: NodeId) -> &[(NodeId, NodeId)] {
        match self.get(id) {
            PickleNode::Dict(p) => p,
            _ => &[],
        }
    }
    fn fields(&self, state: NodeId) -> impl Iterator<Item = (&str, NodeId)> {
        self.pairs(state)
            .iter()
            .chain(self.seq(state).iter().flat_map(move |s| self.pairs(*s)))
            .filter_map(move |(k, v)| self.str_ref(*k).map(|n| (n, *v)))
    }
    fn code(&self, id: NodeId) -> Option<(&str, usize)> {
        let PickleNode::Object {
            class,
            state: Some(s),
            ..
        } = self.get(id)
        else {
            return None;
        };
        if self.symbol(*class).1 != "PyCode" {
            return None;
        }
        let seq = self.seq(*s);
        let src = seq.get(1).and_then(|id| self.expr(*id))?;
        let line = seq
            .get(2)
            .and_then(|loc| self.seq(*loc).get(1))
            .and_then(|id| self.as_u64(*id))
            .unwrap_or(1) as usize;
        Some((src, line))
    }
}

fn put(
    out: &mut TextTree,
    source: &str,
    kind: &'static str,
    speaker: &str,
    line: usize,
    label: &str,
) {
    if !out.reserve(source.len() + speaker.len() + label.len()) {
        return;
    }
    out.rows.push(Row {
        source: source.into(),
        kind,
        speaker: speaker.into(),
        line,
        label: label.into(),
    });
}

// Tokenize only literals, identifiers and punctuation. This is enough to distinguish an actual
// text parameter or translation call from a comment, a filename or Python source inside a string.
#[derive(Clone, Copy)]
struct Token<'a> {
    raw: &'a str,
    line: usize,
    literal: bool,
}
fn tokens<'a>(mut code: &'a str, mut line: usize, mut consume: impl FnMut(Token<'a>)) {
    while !code.is_empty() {
        let b = code.as_bytes();
        if b[0].is_ascii_whitespace() {
            line += usize::from(b[0] == b'\n');
            code = &code[1..];
            continue;
        }
        if b[0] == b'#' {
            code = code
                .get(code.find('\n').unwrap_or(code.len())..)
                .unwrap_or("");
            continue;
        }
        let mut n = 1;
        let mut literal = false;
        let prefix = b
            .iter()
            .take(2)
            .take_while(|&&c| matches!(c, b'u' | b'U' | b'r' | b'R'))
            .count();
        if b.get(prefix).is_some_and(|c| matches!(c, b'\'' | b'"')) {
            literal = true;
            let q = b[prefix];
            let width = if b[prefix..].starts_with(&[q, q, q]) {
                3
            } else {
                1
            };
            n = prefix + width;
            let mut closed = false;
            while n < b.len() {
                if b[n] == b'\\' {
                    n = (n + 2).min(b.len());
                    continue;
                }
                if b[n] == q && (width == 1 || b[n..].starts_with(&[q, q, q])) {
                    n += width;
                    closed = true;
                    break;
                }
                n += 1;
            }
            if !closed {
                return;
            }
        } else if b[0].is_ascii_alphanumeric() || b[0] == b'_' {
            while n < b.len() && (b[n].is_ascii_alphanumeric() || b[n] == b'_') {
                n += 1;
            }
        } else {
            n = code.chars().next().unwrap().len_utf8();
        }
        let raw = &code[..n];
        consume(Token { raw, line, literal });
        line += raw.bytes().filter(|&c| c == b'\n').count();
        code = &code[n..];
    }
}

fn literal(raw: &str) -> Option<String> {
    let mut exact = false;
    tokens(raw, 1, |t| {
        if t.literal && t.raw.len() == raw.len() {
            exact = true;
        }
    });
    if !exact {
        return None;
    }
    let pos = raw.find(['\'', '"'])?;
    let s = &raw[pos..];
    let q = s.as_bytes()[0];
    if s.as_bytes().starts_with(&[q, q, q]) {
        if s.len() < 6 {
            return None;
        }
        if raw[..pos].eq_ignore_ascii_case("r") || raw[..pos].to_ascii_lowercase().contains('r') {
            return Some(s[3..s.len() - 3].to_owned());
        }
        return decode_python_string_literal(&s[2..s.len() - 2]);
    }
    decode_python_string_literal(raw)
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.as_bytes()[0].is_ascii_digit()
}

// Only record literals assigned to variables actually displayed by a text widget.
pub(crate) fn scan_code(
    code: &str,
    line: usize,
    refs: Option<&HashSet<String>>,
    out: &mut TextTree,
    label: &str,
) {
    if !out.inspect(code.len()) {
        return;
    }
    let mut prev = [""; 3];
    tokens(code, line, |token| {
        if token.literal && !out.overflow {
            if prev[2] == "("
                && matches!(
                    prev[1],
                    "_" | "_p" | "__" | "Text" | "Notify" | "Confirm" | "notify" | "input"
                )
                && let Some(s) = literal(token.raw)
            {
                put(out, &s, "ui", "", token.line, label);
            } else if prev[2] == "="
                && identifier(prev[1])
                && refs.is_none_or(|r| r.contains(prev[1]))
                && let Some(s) = literal(token.raw)
            {
                out.assignment(prev[1], s, token.line);
            }
        }
        prev.rotate_left(1);
        prev[2] = token.raw;
    });
}

pub(crate) fn decode(data: &[u8]) -> CoreResult<TextTree> {
    let packed = script_slot(data)?;
    let mut raw = Vec::new();
    ZlibDecoder::new(packed)
        .take((MAX_RAW + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| CoreError::user("RPYC 原始语法树解压失败。"))?;
    if raw.len() > MAX_RAW {
        return Err(CoreError::user("RPYC 语法树超过单文件上限。"));
    }
    let (arena, root) = parse_pickle(&raw, true)?;
    let statements = *arena
        .seq(root)
        .get(1)
        .filter(|n| matches!(arena.get(**n), PickleNode::List(_) | PickleNode::Tuple(_)))
        .ok_or_else(|| CoreError::user("没有找到 Ren’Py 编译语句列表。"))?;
    let mut out = TextTree::default();
    let mut seen = HashSet::new();
    let mut pending = vec![(statements, None::<NodeId>)];
    let mut visits = 0usize;
    while let Some((id, mut label_id)) = pending.pop() {
        visits += 1;
        if visits + pending.len() > MAX_VISITS || out.overflow {
            return Err(CoreError::user("RPYC 语法树遍历超过上限。"));
        }
        if !seen.insert(id.0) {
            continue;
        }
        match arena.get(id) {
            PickleNode::Object {
                class,
                state: Some(state),
                ..
            } => {
                let (module, kind) = arena.symbol(*class);
                if !out.inspect(arena.seq(*state).len()) {
                    break;
                }
                let field_budget = arena.pairs(*state).len()
                    + arena.seq(*state).len()
                    + arena
                        .seq(*state)
                        .iter()
                        .fold(0usize, |n, v| n.saturating_add(arena.pairs(*v).len()));
                if !out.inspect(field_budget.saturating_mul(8)) {
                    break;
                }
                let field = |key: &str| {
                    arena
                        .fields(*state)
                        .find(|(name, _)| *name == key)
                        .map(|(_, v)| v)
                };
                let text = |key: &str| field(key).and_then(|v| arena.expr(v));
                let line = field("linenumber")
                    .and_then(|v| arena.as_u64(v))
                    .or_else(|| {
                        field("location")
                            .and_then(|v| arena.seq(v).get(1))
                            .and_then(|v| arena.as_u64(*v))
                    })
                    .unwrap_or(1) as usize;
                if module == "renpy.ast"
                    && kind != "TranslateString"
                    && kind.starts_with("Translate")
                    && text("language").is_some_and(|l| !l.is_empty())
                {
                    continue;
                }
                if module == "renpy.ast" && kind == "Label" {
                    label_id = field("_name")
                        .or_else(|| field("name"))
                        .filter(|v| arena.str_ref(*v).is_some());
                }
                let label = label_id.and_then(|v| arena.str_ref(v)).unwrap_or("");
                match (module, kind) {
                    ("renpy.ast", "Say") => {
                        if let Some(s) = text("what") {
                            let who = text("who").unwrap_or("");
                            put(
                                &mut out,
                                s,
                                if who.is_empty() {
                                    "narration"
                                } else {
                                    "dialogue"
                                },
                                who,
                                line,
                                label,
                            );
                        }
                    }
                    ("renpy.ast", "Menu") => {
                        if let Some(items) = field("items") {
                            for item in arena.seq(items) {
                                if let Some(s) =
                                    arena.seq(*item).first().and_then(|v| arena.expr(*v))
                                {
                                    put(&mut out, s, "menu", "", line, label);
                                }
                            }
                        }
                    }
                    ("renpy.ast", "TranslateString") => {
                        if let Some(s) = text("old") {
                            put(&mut out, s, "ui", "", line, label);
                        }
                    }
                    ("renpy.ast", "PyCode") => {
                        if let Some((source, lineno)) = arena.code(id) {
                            scan_code(source, lineno, None, &mut out, label);
                            continue;
                        }
                    }
                    ("renpy.ast", "Define" | "Default") => {
                        if let (Some(var), Some((expr, _))) =
                            (text("varname"), field("code").and_then(|v| arena.code(v)))
                        {
                            if !out.inspect(expr.len()) {
                                break;
                            }
                            if let Some((_, args)) = expr.split_once('(')
                                && matches!(
                                    expr.split('(').next().unwrap_or("").trim(),
                                    "Character"
                                        | "DynamicCharacter"
                                        | "ADVCharacter"
                                        | "NVLCharacter"
                                )
                            {
                                let mut first = None;
                                tokens(args, line, |t| {
                                    if first.is_none() && t.literal {
                                        first = literal(t.raw);
                                    }
                                });
                                if let Some(s) = first
                                    && out.reserve(var.len() + s.len())
                                {
                                    out.characters.insert(var.into(), s);
                                }
                            }
                            if out.inspect(expr.len())
                                && let Some(s) = literal(expr.trim())
                            {
                                out.assignment(var, s, line);
                            }
                        }
                    }
                    ("renpy.sl2.slast", "SLDisplayable") => {
                        let mut display = |expr: &str| {
                            let e = expr.trim();
                            if !out.inspect(e.len()) {
                                return;
                            }
                            if identifier(e) {
                                if out.reserve(e.len()) {
                                    out.display_vars.insert(e.into());
                                }
                            } else if let Some(s) = literal(e) {
                                put(&mut out, &s, "ui", "", line, label);
                            } else {
                                scan_code(e, line, None, &mut out, label);
                            }
                        };
                        let text_widget = matches!(
                            text("name"),
                            Some("text" | "textbutton" | "label" | "tooltip")
                        ) || field("displayable").is_some_and(|v| {
                            matches!(
                                arena.symbol(v),
                                ("renpy.text.text", "Text")
                                    | ("renpy.ui", "_textbutton" | "_label")
                            )
                        });
                        if text_widget
                            && let Some(e) = field("positional")
                                .and_then(|v| arena.seq(v).first())
                                .and_then(|v| arena.expr(*v))
                        {
                            display(e);
                        }
                        if let Some(kw) = field("keyword") {
                            for pair in arena.seq(kw) {
                                if let [key, v] = arena.seq(*pair)
                                    && matches!(
                                        arena.str_ref(*key),
                                        Some("tooltip" | "prompt" | "message" | "title" | "text")
                                    )
                                    && let Some(e) = arena.expr(*v)
                                {
                                    display(e);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                // Follow structural children only. "next" links can cross labels and language branches.
                for (key, v) in arena.fields(*state) {
                    if matches!(
                        key,
                        "block"
                            | "entries"
                            | "items"
                            | "children"
                            | "screen"
                            | "code"
                            | "atl"
                            | "otherwise"
                            | "blocks"
                    ) {
                        pending.push((v, label_id));
                    }
                }
            }
            PickleNode::Tuple(seq) | PickleNode::List(seq) => {
                pending.extend(seq.iter().rev().map(|v| (*v, label_id)))
            }
            _ => {}
        }
    }
    if out.overflow {
        return Err(CoreError::user("RPYC 文本或语句遍历超过单文件上限。"));
    }
    out.rows.sort_by_key(|r| r.line);
    Ok(out)
}
