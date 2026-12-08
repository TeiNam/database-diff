import { useRef, useState, useSyncExternalStore, type FormEvent } from 'react';
import u from '../features/upload/UploadDialog.module.css';
import { trapTab, useBackdropClose, useDialogFocus } from '../hooks/useDialog';
import { currentDialog, subscribeDialogs, type DialogRequest } from '../lib/dialogs';
import p from '../pages/Page.module.css';
import s from './DialogHost.module.css';

// askConfirm·askText·notify 의 모달. 앱 루트에 한 번 둔다
export function DialogHost() {
  const request = useSyncExternalStore(subscribeDialogs, currentDialog);
  // 요청마다 새로 마운트해 입력값과 포커스를 처음부터 잡는다
  return request ? <DialogBox key={request.id} request={request} /> : null;
}

function DialogBox({ request }: { request: DialogRequest }) {
  const [text, setText] = useState('');
  const dialogRef = useRef<HTMLDivElement>(null);
  const cancel = () => request.settle(null);
  useDialogFocus(dialogRef, cancel);
  const backdrop = useBackdropClose(cancel);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    request.settle(text);
  };
  return (
    <div className={u.backdrop} role="presentation" {...backdrop}>
      <div ref={dialogRef} className={`${u.dialog} ${s.dialog}`} role="dialog" aria-modal="true" aria-labelledby="dialog-host-message" onClick={(e) => e.stopPropagation()} onKeyDown={trapTab}>
        <form className={s.form} onSubmit={submit}>
          <p id="dialog-host-message" className={s.message}>{request.message}</p>
          {request.input && (
            <input className={p.input} type={request.input} aria-labelledby="dialog-host-message" autoComplete={request.input === 'password' ? 'new-password' : 'off'}
              value={text} onChange={(e) => setText(e.target.value)} />
          )}
          <footer className={u.foot}>
            {request.canCancel && <button type="button" className={u.btn} onClick={cancel}>취소</button>}
            <button type="submit" className={`${u.btn} ${u.primary}`}>확인</button>
          </footer>
        </form>
      </div>
    </div>
  );
}
