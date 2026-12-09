import { Route, Routes } from 'react-router';
import { AboutHost } from './features/desktop/AboutDialog';
import { AppShell } from './layout/AppShell';
import { DialogHost } from './layout/DialogHost';
import { HistoryPage } from './pages/HistoryPage';
import { HomePage } from './pages/HomePage';
import { LoginPage } from './pages/LoginPage';
import { NotFoundPage } from './pages/NotFoundPage';
import { ObjectHistoryPage } from './pages/ObjectHistoryPage';
import { SchemaPage } from './pages/SchemaPage';
import { UsersPage } from './pages/UsersPage';

export function App() {
  return (
    <>
      <Routes>
        <Route path="/login" element={<LoginPage />} />
        <Route element={<AppShell />}>
          <Route index element={<HomePage />} />
          <Route path="db/:dbId/schema/:schemaId" element={<SchemaPage />} />
          <Route path="db/:dbId/schema/:schemaId/history" element={<HistoryPage />} />
          <Route path="objects/:objectId" element={<ObjectHistoryPage />} />
          <Route path="admin/users" element={<UsersPage />} />
          <Route path="*" element={<NotFoundPage />} />
        </Route>
      </Routes>
      {/* askConfirm·askText·notify 의 모달. 주소가 바뀌면 남은 요청은 취소로 닫힌다 */}
      <DialogHost />
      {/* 데스크톱 메뉴 "정보". 다른 모달 위에 뜨도록 DialogHost 뒤에 둔다 (Escape 는 맨 위 모달만 닫는다) */}
      <AboutHost />
    </>
  );
}
