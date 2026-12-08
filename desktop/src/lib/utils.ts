import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';
import type { ParsePreview, Provider, ProviderCatalog, QualityWarning } from './types';

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function isLocalGatewayUrl(rawUrl: string, port: number): boolean {
  const trimmed = rawUrl.trim().replace(/\/+$/, '');
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    const host = parsed.hostname.toLowerCase();
    return (
      parsed.protocol === 'http:' &&
      (host === '127.0.0.1' || host === 'localhost') &&
      Number(parsed.port) === port
    );
  } catch {
    return false;
  }
}

export function formatTimeStamp(date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export function extractGameName(root: string): string {
  const trimmed = root.trim().replace(/[\\/]+$/, '');
  if (!trimmed) return '';
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

export function samePathIgnoreCase(a: string, b: string): boolean {
  const norm = (s: string) =>
    s.trim().replace(/^"+|"+$/g, '').replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase();
  const na = norm(a);
  const nb = norm(b);
  return na.length > 0 && na === nb;
}

/**
 * 归一化 API 地址用于服务商预设匹配：
 * 用户填写到 /chat/completions、/messages 或多加 /v1 时仍能正确识别对应服务商与预设模型。
 */
function canonicalApiOriginPath(rawUrl: string): { exact: string; baseWithoutV1: string } {
  let u = rawUrl.trim().replace(/\/+$/, '').toLowerCase();
  for (const suffix of ['/chat/completions', '/messages', '/models']) {
    if (u.endsWith(suffix)) {
      u = u.slice(0, -suffix.length).replace(/\/+$/, '');
      break;
    }
  }
  const baseWithoutV1 = u.endsWith('/v1') ? u.slice(0, -3).replace(/\/+$/, '') : u;
  return { exact: u, baseWithoutV1 };
}

export function findProviderByUrl(
  catalog: ProviderCatalog,
  baseUrl: string
): Provider | null {
  const target = canonicalApiOriginPath(baseUrl);
  if (!target.exact) return null;

  for (const item of catalog.items) {
    if (!item.url) continue;
    const cand = canonicalApiOriginPath(item.url);
    if (cand.exact === target.exact) {
      return item;
    }
  }
  for (const item of catalog.items) {
    if (!item.url) continue;
    const cand = canonicalApiOriginPath(item.url);
    if (cand.baseWithoutV1 && cand.baseWithoutV1 === target.baseWithoutV1) {
      return item;
    }
  }
  return null;
}

export interface ProviderSpecialRules {
  ignoresTemperature: boolean;
  ignoresThinkingToggle: boolean;
  temperatureHint?: string;
  thinkingHint?: string;
}

/** 与后端 api.rs / zz_live_translator.rpy 服务商协议特殊处理规则严格对齐。 */
export function detectProviderRules(baseUrl: string): ProviderSpecialRules {
  const raw = baseUrl.trim();
  if (!raw) {
    return { ignoresTemperature: false, ignoresThinkingToggle: false };
  }
  let host = '';
  try {
    host = new URL(raw).hostname.toLowerCase();
  } catch {
    return { ignoresTemperature: false, ignoresThinkingToggle: false };
  }

  if (host === 'api.openai.com') {
    return {
      ignoresTemperature: true,
      ignoresThinkingToggle: true,
      temperatureHint: '当前为 OpenAI 官方接口，请求时会自动忽略温度参数以兼容各代模型',
      thinkingHint: 'OpenAI 官方接口自动改用 max_completion_tokens 且不发送 thinking 字段',
    };
  }
  if (host === 'api.anthropic.com') {
    return {
      ignoresTemperature: true,
      ignoresThinkingToggle: false,
      temperatureHint: 'Anthropic Claude 官方接口不发送温度参数（当前模型拒绝非默认值）',
      thinkingHint: 'Claude 关闭思考时发送 effort: low 降低开销，开启后恢复默认深度',
    };
  }
  return { ignoresTemperature: false, ignoresThinkingToggle: false };
}

/**
 * 与后端 crates/core/src/regex_check.rs 完全一致的基础正则子集校验：
 * 提前在前端列表编辑器中标出不支持的转义或量词，避免点击保存时才弹窗报错。
 */
export function validateSkipPatternClient(pattern: string): string | null {
  if (!pattern.trim()) {
    return '规则不能为空白字符串';
  }
  const chars = Array.from(pattern);
  let inClass = false;
  let i = 0;

  const isValidQuantifier = (inner: string): boolean => {
    const parts = inner.split(',');
    if (parts.length > 2) return false;
    const first = parts[0] ?? '';
    if (!first || !/^\d+$/.test(first)) return false;
    if (parts.length === 1) return true;
    const second = parts[1] ?? '';
    return second === '' || /^\d+$/.test(second);
  };

  while (i < chars.length) {
    const ch = chars[i];
    if (ch === '\\' && i + 1 < chars.length) {
      i += 1;
      const escaped = chars[i];
      if (/^[A-Za-z0-9]$/.test(escaped) && !'dDsSwWbBAnrtfav'.includes(escaped)) {
        return `不支持扩展转义或反向引用 \\${escaped}（仅支持常用字符转义与字符类）`;
      }
      i += 1;
      continue;
    }
    if (ch === '[') {
      if (inClass) {
        return '不支持嵌套字符类，字面量方括号请使用 \\[ 转义';
      }
      inClass = true;
    } else if (ch === ']') {
      inClass = false;
    } else if (!inClass && ch === '{') {
      const rest = chars.slice(i + 1);
      const relEnd = rest.indexOf('}');
      const valid =
        relEnd >= 0 && isValidQuantifier(rest.slice(0, relEnd).join(''));
      if (!valid) {
        return '次数限定请用 {n}、{n,} 或 {n,m}；字面量花括号请用 \\{ 转义';
      }
      i = i + 1 + relEnd;
    } else if (
      !inClass &&
      ch === '(' &&
      i + 1 < chars.length &&
      chars[i + 1] === '?' &&
      (i + 2 >= chars.length || chars[i + 2] !== ':')
    ) {
      return '仅支持普通组 (...) 与非捕获组 (?:...)，不支持命名组或前后查找';
    }
    i += 1;
  }

  if (inClass) {
    return '字符类 [ 缺少闭合的 ]';
  }

  try {
    // 兼容 Python \A 锚点在 JS RegExp 下预检时替换为 ^
    new RegExp(pattern.replace(/\\A/g, '^'));
  } catch {
    return '正则表达式语法无效（请检查括号或转义符）';
  }
  return null;
}

/** 剪贴板写入（兼容 WebView2 异步 IPC 之后 navigator.clipboard 失焦拒权场景）。 */
export async function copyTextToClipboard(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // 回退到 DOM execCommand 复制
    }
  }
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.setAttribute('readonly', 'true');
  textarea.style.position = 'fixed';
  textarea.style.opacity = '0';
  textarea.style.pointerEvents = 'none';
  document.body.appendChild(textarea);
  textarea.select();
  const ok = document.execCommand('copy');
  document.body.removeChild(textarea);
  if (!ok) {
    throw new Error('写入系统剪贴板失败，请重试。');
  }
}

const PAIRED_RENPY_TAGS = new Set([
  'b', 'i', 'u', 's', 'a', 'k', 'color', 'size', 'font',
  'alpha', 'outlinecolor', 'cps', 'rt', 'rb', 'plain',
]);
const PRINTF_RE = /%(?:\([A-Za-z_]\w*\))?[#0\-+]?(?:\d+|\*)?(?:\.(?:\d+|\*))?[diouxXeEfFgGcrs%]/g;
const SPEAKER_LEAK_RE = /<\s*说话人\s*[:：][^>\n]+>/;

function inspectRenpyTagsTs(text: string): { tags: string[]; syntaxBad: boolean; nestingBad: boolean } {
  const tags: string[] = [];
  const stack: string[] = [];
  let syntaxBad = false;
  let nestingBad = false;
  let i = 0;
  while (i < text.length) {
    if (text[i] === '{') {
      if (text[i + 1] === '{') {
        i += 2;
        continue;
      }
      const start = i;
      i += 1;
      while (i < text.length && text[i] !== '}' && text[i] !== '{') i += 1;
      if (i < text.length && text[i] === '}') {
        const tag = text.slice(start, i + 1);
        const inner = text.slice(start + 1, i).trim();
        const isClose = inner.startsWith('/');
        const base = (isClose ? inner.slice(1) : inner).split('=')[0].trim().toLowerCase();
        if (PAIRED_RENPY_TAGS.has(base)) {
          if (isClose) {
            const pos = stack.lastIndexOf(base);
            if (pos === -1) {
              nestingBad = true;
            } else {
              if (pos + 1 !== stack.length) nestingBad = true;
              stack.splice(pos, 1);
            }
          } else {
            stack.push(base);
          }
        }
        tags.push(tag);
        i += 1;
      } else {
        syntaxBad = true;
      }
    } else if (text[i] === '}') {
      if (text[i + 1] === '}') {
        i += 2;
      } else {
        syntaxBad = true;
        i += 1;
      }
    } else {
      i += 1;
    }
  }
  if (stack.length > 0) nestingBad = true;
  tags.sort();
  return { tags, syntaxBad, nestingBad };
}

function inspectRenpyVarsTs(text: string): { vars: string[]; syntaxBad: boolean } {
  const vars: string[] = [];
  let syntaxBad = false;
  let i = 0;
  while (i < text.length) {
    if (text[i] === '[') {
      if (text[i + 1] === '[') {
        i += 2;
        continue;
      }
      const start = i;
      i += 1;
      while (i < text.length && text[i] !== ']' && text[i] !== '[') i += 1;
      if (i < text.length && text[i] === ']') {
        vars.push(text.slice(start, i + 1));
        i += 1;
      } else {
        syntaxBad = true;
      }
    } else if (text[i] === ']') {
      if (text[i + 1] === ']') {
        i += 2;
      } else {
        syntaxBad = true;
        i += 1;
      }
    } else {
      i += 1;
    }
  }
  vars.sort();
  return { vars, syntaxBad };
}

function containsAsciiWordCi(haystack: string, needle: string): boolean {
  if (!needle) return false;
  const hay = haystack.toLowerCase();
  const ndl = needle.toLowerCase();
  let start = 0;
  const isAlnum = (ch: string) => /^[a-z0-9]$/.test(ch);
  while (start < hay.length) {
    const pos = hay.indexOf(ndl, start);
    if (pos === -1) return false;
    const end = pos + ndl.length;
    const leftOk = pos === 0 || !isAlnum(hay[pos - 1]);
    const rightOk = end === hay.length || !isAlnum(hay[end]);
    if (leftOk && rightOk) return true;
    start = pos + 1;
  }
  return false;
}

function protectedNameWarnings(source: string, translation: string, names: string[]): QualityWarning[] {
  if (!translation.trim()) return [];
  const missing = names
    .map((n) => n.trim())
    .filter((n) => n && containsAsciiWordCi(source, n) && !containsAsciiWordCi(translation, n));
  return missing.length
    ? [{ code: 'protected_name_missing', severity: 'warning', message: `疑似丢失保护人名：${missing.join('、')}` }]
    : [];
}

export function refreshPreviewNames(preview: ParsePreview, names: string[]): ParsePreview {
  const entries = preview.entries.map((entry) => ({
    ...entry,
    warnings: [
      ...entry.warnings.filter((w) => w.code !== 'protected_name_missing'),
      ...protectedNameWarnings(entry.source, entry.translation, names),
    ],
  }));
  const warning_count = entries.filter((e) =>
    !e.warnings.some((w) => w.severity === 'error') && e.warnings.some((w) => w.severity === 'warning')
  ).length;
  return { ...preview, entries, warning_count };
}

/** 前端即时复核预览区手动编辑后的译文告警，与后端 parser::validate_entry 规则保持一致。 */
export function validatePreviewTranslation(
  source: string,
  translation: string,
  protectedNames: string[]
): QualityWarning[] {
  const warnings: QualityWarning[] = [];
  const trimmed = translation.trim();
  if (!trimmed) {
    return [{ code: 'empty', severity: 'error', message: '译文为空，无法写入草稿。' }];
  }

  const srcTags = inspectRenpyTagsTs(source);
  const trTags = inspectRenpyTagsTs(translation);
  if (trTags.syntaxBad) {
    warnings.push({
      code: 'tag_mismatch',
      severity: 'warning',
      message: '译文存在未闭合的 `{` 或孤立的 `}`，在 Ren\'Py 中可能引发渲染报错。',
    });
  } else if (srcTags.tags.join('\0') !== trTags.tags.join('\0')) {
    warnings.push({
      code: 'tag_mismatch',
      severity: 'warning',
      message: `Ren'Py 文本标签不一致：原文 ${srcTags.tags.join(' ') || '无'} vs 译文 ${trTags.tags.join(' ') || '无'}`,
    });
  } else if (trTags.nestingBad) {
    warnings.push({
      code: 'tag_mismatch',
      severity: 'warning',
      message: '译文中的 Ren\'Py 成对标签顺序颠倒或嵌套未闭合（如 {/b}...{b}），可能导致游戏报错。',
    });
  }

  const srcVars = inspectRenpyVarsTs(source);
  const trVars = inspectRenpyVarsTs(translation);
  if (trVars.syntaxBad) {
    warnings.push({
      code: 'var_mismatch',
      severity: 'warning',
      message: '译文存在未闭合的 `[` 或孤立的 `]`，在 Ren\'Py 中可能引发插值报错。',
    });
  } else if (srcVars.vars.join('\0') !== trVars.vars.join('\0')) {
    warnings.push({
      code: 'var_mismatch',
      severity: 'warning',
      message: `Ren'Py 变量占位符不一致：原文 ${srcVars.vars.join(' ') || '无'} vs 译文 ${trVars.vars.join(' ') || '无'}`,
    });
  }

  const extractPrintf = (s: string) =>
    (s.match(PRINTF_RE) ?? []).filter((m) => m !== '%%').sort();
  const srcPrintf = extractPrintf(source);
  const trPrintf = extractPrintf(translation);
  if (srcPrintf.join('\0') !== trPrintf.join('\0')) {
    warnings.push({
      code: 'printf_mismatch',
      severity: 'warning',
      message: `printf 占位符不一致：原文 ${srcPrintf.join(' ') || '无'} vs 译文 ${trPrintf.join(' ') || '无'}`,
    });
  }

  warnings.push(...protectedNameWarnings(source, translation, protectedNames));

  if (SPEAKER_LEAK_RE.test(trimmed)) {
    warnings.push({
      code: 'speaker_tag_leak',
      severity: 'warning',
      message: '译文误保留了提示词中的 `<说话人: ...>` 上下文标签，请删除。',
    });
  }

  const stripMarkup = (s: string) =>
    s.replace(/\{\{|\}\}|\[\[|\]\]/g, '').replace(/\{[^}]*\}|\[[^\]]*\]/g, '').trim();
  const plainSrc = stripMarkup(source);
  const plainTr = stripMarkup(trimmed);
  const asciiCount = (plainSrc.match(/[A-Za-z]/g) ?? []).length;
  const isPureName = protectedNames.some((n) => n.trim().toLowerCase() === plainSrc.toLowerCase());
  if (plainTr === plainSrc && asciiCount >= 4 && !isPureName) {
    warnings.push({
      code: 'echo',
      severity: 'warning',
      message: '译文与英文原文完全一致（疑似未翻译或原样复读）。',
    });
  }

  return warnings;
}
