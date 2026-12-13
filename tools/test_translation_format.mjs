import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { validatePreviewTranslation } from '../desktop/src/lib/utils.ts';

// 与 Rust 安装器和 Ren'Py 运行时共用样本，避免编辑后前端解除后端的阻断错误。
const cases = JSON.parse(readFileSync(new URL('./translation-format-cases.json', import.meta.url), 'utf8'));
for (const [source, translation, valid] of cases) {
  const warnings = validatePreviewTranslation(source, translation, []);
  assert.equal(!warnings.some(w => w.severity === 'error'), valid, source + ' → ' + translation);
}
console.log('PASS', cases.length, 'preview translation format cases');
