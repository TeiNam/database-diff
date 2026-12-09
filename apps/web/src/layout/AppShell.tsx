import { useEffect, useState, type CSSProperties } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Navigate, Outlet, useNavigate } from 'react-router';
import { DOWNLOAD_FAILED_EVENT, UNAUTHORIZED_EVENT } from '../api/client';
import { queryKeys, useMe } from '../api/hooks';
import { Banner } from '../components/Banner';
import u from '../features/upload/UploadDialog.module.css';
import s from './AppShell.module.css';
import { Footer } from './Footer';
import { Sidebar } from './Sidebar';
import { SidebarResizer } from './SidebarResizer';
import { Topbar } from './Topbar';
import { useSidebarWidth } from './useSidebarWidth';

const DOWNLOAD_FAILED_MESSAGE = '내려받기에 실패했습니다. 다운로드 폴더의 권한과 남은 공간을 확인하세요';

export function AppShell() {
  const me = useMe();
  const navigate = useNavigate();
  const client = useQueryClient();
  const sidebar = useSidebarWidth();
  const [hasDownloadFailed, setHasDownloadFailed] = useState(false);
  useEffect(() => {
    // 만료된 세션의 캐시를 비워야 로그인 화면이 남은 me 값을 보고 다시 홈으로 되돌리지 않는다
    const onUnauthorized = () => {
      client.clear();
      client.setQueryData(queryKeys.me, null);
      navigate('/login', { replace: true });
    };
    window.addEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
  }, [navigate, client]);
  useEffect(() => {
    // 내보내기 대화상자는 이미 닫혔고 실패가 웹의 catch 에 닿지 않으므로 셸 전체에서 알린다
    const onDownloadFailed = () => setHasDownloadFailed(true);
    window.addEventListener(DOWNLOAD_FAILED_EVENT, onDownloadFailed);
    return () => window.removeEventListener(DOWNLOAD_FAILED_EVENT, onDownloadFailed);
  }, []);
  const isDesktop = Boolean(me.data?.desktop);
  useEffect(() => {
    // 데스크톱 창에서만 쓰는 OS 앱다운 스타일(global.css 의 [data-desktop])
    document.documentElement.toggleAttribute('data-desktop', isDesktop);
    return () => document.documentElement.removeAttribute('data-desktop');
  }, [isDesktop]);
  if (me.isPending) return <p className={s.loading}>불러오는 중…</p>;
  if (!me.data) return <Navigate to="/login" replace />;
  return (
    <div className={s.shell}>
      <Topbar me={me.data} />
      <div className={s.body} style={{ '--sidebar-w': `${sidebar.width}px` } as CSSProperties}>
        <Sidebar />
        <SidebarResizer width={sidebar.width} onChange={sidebar.setWidth} onCommit={sidebar.saveWidth} onReset={sidebar.reset} />
        <main className={s.main} id="main">
          {hasDownloadFailed && (
            <div className={s.stickyNotice}>
              <Banner tone="warn" role="alert">
                <div className={s.notice}>
                  {DOWNLOAD_FAILED_MESSAGE}
                  <button type="button" className={u.btn} onClick={() => setHasDownloadFailed(false)}>닫기</button>
                </div>
              </Banner>
            </div>
          )}
          <Outlet />
        </main>
      </div>
      <Footer />
    </div>
  );
}
