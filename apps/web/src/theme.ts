import { useCallback, useEffect, useRef, useState } from 'react';
import { readStorage, writeStorage } from './lib/storage';

export type Theme = 'dark' | 'light';
const STORAGE_KEY = 'tdm-theme';
const LIGHT_QUERY = '(prefers-color-scheme: light)';

function savedTheme(): Theme | null {
  const saved = readStorage(STORAGE_KEY);
  return saved === 'dark' || saved === 'light' ? saved : null;
}

export function initialTheme(): Theme {
  return savedTheme() ?? (window.matchMedia?.(LIGHT_QUERY).matches ? 'light' : 'dark');
}

// 사용자가 직접 고른 경우에만 저장한다 (그 전에는 시스템 설정을 따르고, 시스템 설정이 바뀌면 바로 따라간다)
export function useTheme() {
  const [theme, setTheme] = useState<Theme>(initialTheme);
  // 저장소가 막혀 저장하지 못해도 이번 실행에서 직접 고른 테마는 지킨다
  const hasChosen = useRef(false);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);
  useEffect(() => {
    const query = window.matchMedia?.(LIGHT_QUERY);
    if (!query) return;
    const onChange = (event: MediaQueryListEvent) => {
      if (!hasChosen.current && savedTheme() === null) setTheme(event.matches ? 'light' : 'dark');
    };
    query.addEventListener('change', onChange);
    // 첫 렌더와 구독 사이에 바뀐 시스템 설정도 놓치지 않는다
    if (!hasChosen.current && savedTheme() === null) setTheme(query.matches ? 'light' : 'dark');
    return () => query.removeEventListener('change', onChange);
  }, []);
  const toggle = useCallback(() => {
    hasChosen.current = true;
    setTheme((current) => {
      const next = current === 'dark' ? 'light' : 'dark';
      writeStorage(STORAGE_KEY, next);
      return next;
    });
  }, []);
  return { theme, toggle };
}
