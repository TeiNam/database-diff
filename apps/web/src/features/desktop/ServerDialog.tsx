import { useRef, useState } from 'react';
import { useDesktopServer, useSetDesktopServer } from '../../api/hooks';
import { Icon } from '../../components/Icon';
import { trapTab, useBackdropClose, useDialogFocus } from '../../hooks/useDialog';
import { copyText } from '../../lib/clipboard';
import p from '../../pages/Page.module.css';
import t from '../transfer/transfer.module.css';
import u from '../upload/UploadDialog.module.css';

const DEFAULT_PORT = 3000;
const PORT_INVALID = '포트는 1–65535 사이의 정수입니다';
const RISK_NOTICE = '서버를 켜면 같은 네트워크의 누구나 로그인 화면에 접속할 수 있습니다. 로그인 비밀번호·세션 쿠키·.tdm 파일 암호·DDL 은 암호화되지 않은 HTTP 로 오갑니다. 믿을 수 있는 네트워크에서만 켜세요.';

// 데스크톱 앱의 LAN 서버를 켜고 끈다. 켜져 있으면 같은 네트워크에서 접속할 주소를 보여 준다
export function ServerDialog({ onClose }: { onClose: () => void }) {
  const server = useDesktopServer();
  const setServer = useSetDesktopServer();
  // 고치기 전에는 저장된 포트를 보인다 (불러오는 중이거나 못 불러오면 기본값)
  const [portDraft, setPortDraft] = useState<string | null>(null);
  const [isPortInvalid, setIsPortInvalid] = useState(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  useDialogFocus(dialogRef, onClose);
  const backdrop = useBackdropClose(onClose);
  const status = server.data;
  const isOn = status?.on ?? false;
  const port = portDraft ?? String(status?.port ?? DEFAULT_PORT);
  // 처음 상태를 받기 전과 요청 중에는 누르지 못한다
  const isBusy = server.isPending || setServer.isPending;
  // 서버의 400 문구(입력값이 올바르지 않습니다)는 포트의 조건을 말하지 않으므로 보내기 전에 검사한다
  const turnOn = () => {
    const n = Number(port);
    const isValid = Number.isInteger(n) && n >= 1 && n <= 65535;
    setIsPortInvalid(!isValid);
    if (isValid) setServer.mutate({ on: true, port: n });
  };

  return (
    <div className={u.backdrop} role="presentation" {...backdrop}>
      <div ref={dialogRef} className={u.dialog} role="dialog" aria-modal="true" aria-labelledby="server-title" aria-describedby="server-risk" onClick={(e) => e.stopPropagation()} onKeyDown={trapTab}>
        <header className={u.head}>
          <h2 id="server-title">서버</h2>
          <button type="button" className={u.iconBtn} aria-label="닫기" onClick={onClose}><Icon name="x" /></button>
        </header>
        <p id="server-risk" className={u.warn}>{RISK_NOTICE}</p>
        <label className={t.field}>
          포트
          {/* 켜져 있는 동안 바꾼 포트는 반영되지 않으므로 잠근다 */}
          <input className={p.input} type="number" min={1} max={65535} value={port} disabled={isOn} onChange={(e) => setPortDraft(e.target.value)} />
        </label>
        {status?.on && (
          <section>
            <h3 id="server-addresses">접속 주소</h3>
            <ul className={t.list} aria-labelledby="server-addresses">
              {status.addresses.map((a) => (
                <li key={`${a.name} ${a.url}`} className={t.item}>
                  <span>{a.name}</span>
                  <code>{a.url}</code>
                  <CopyButton url={a.url} />
                </li>
              ))}
            </ul>
          </section>
        )}
        {isPortInvalid && <p role="alert" className={u.warn}>{PORT_INVALID}</p>}
        {server.error && <p role="alert" className={u.warn}>{server.error.message}</p>}
        {setServer.error && <p role="alert" className={u.warn}>{setServer.error.message}</p>}
        <footer className={u.foot}>
          <button type="button" className={u.btn} onClick={onClose}>닫기</button>
          <button type="button" className={`${u.btn} ${u.primary}`} disabled={isBusy}
            onClick={() => (isOn ? setServer.mutate({ on: false }) : turnOn())}>
            {isOn ? '끄기' : '켜기'}
          </button>
        </footer>
      </div>
    </div>
  );
}

function CopyButton({ url }: { url: string }) {
  const [result, setResult] = useState<'복사됨' | '복사 실패' | null>(null);
  const copy = () => copyText(url).then(() => setResult('복사됨'), () => setResult('복사 실패'));
  return (
    <>
      <button type="button" className={u.btn} aria-label={`${url} 복사`} onClick={copy}>{result ?? '복사'}</button>
      {/* 스크린리더용 복사 결과 안내 (버튼 이름은 그대로 둔다) */}
      <span role="status" className="visually-hidden">{result}</span>
    </>
  );
}
