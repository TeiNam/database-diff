import { useEffect, useState } from 'react';
import { ABOUT_EVENT, ABOUT_FLAG, UPDATE_EVENT, UPDATE_FLAG } from '../../api/client';

// 데스크톱 셸이 webview.eval 로 남기는 표시 (서버판에서는 늘 비어 있다)
type ShellWindow = Window & { [ABOUT_FLAG]?: unknown; [UPDATE_FLAG]?: unknown };
const VERSION = /^\d+\.\d+\.\d+$/;

const shell = () => window as ShellWindow;

function readUpdate(): string | null {
  const version = shell()[UPDATE_FLAG];
  return typeof version === 'string' && VERSION.test(version) ? version : null;
}

// 셸 메뉴 "정보"를 누르면 열린다. 화면이 뜨기 전에 누른 것도 표시로 받는다. 표시는 한 번만 쓴다
export function useAboutRequest(): { isOpen: boolean; close: () => void } {
  const [isOpen, setIsOpen] = useState(false);
  useEffect(() => {
    const take = () => {
      if (shell()[ABOUT_FLAG] !== true) return;
      shell()[ABOUT_FLAG] = false;
      setIsOpen(true);
    };
    take();
    window.addEventListener(ABOUT_EVENT, take);
    return () => window.removeEventListener(ABOUT_EVENT, take);
  }, []);
  return { isOpen, close: () => setIsOpen(false) };
}

// 셸이 찾은 새 데스크톱 버전 X.Y.Z. 없으면 null
export function useUpdateVersion(): string | null {
  const [version, setVersion] = useState(readUpdate);
  useEffect(() => {
    const read = () => setVersion(readUpdate());
    // 첫 렌더와 구독 사이에 온 알림도 받는다
    read();
    window.addEventListener(UPDATE_EVENT, read);
    return () => window.removeEventListener(UPDATE_EVENT, read);
  }, []);
  return version;
}
