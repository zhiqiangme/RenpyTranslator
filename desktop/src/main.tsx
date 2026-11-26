import * as React from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import './styles/index.css';

// 禁用桌面应用默认右键浏览器菜单（保留输入框/文本区的复制粘贴菜单）。
window.addEventListener('contextmenu', (e) => {
  const target = e.target as HTMLElement | null;
  if (!target) return;
  const tag = target.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || target.closest('.selectable')) {
    return;
  }
  e.preventDefault();
});

createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
