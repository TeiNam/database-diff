import { useEffect, useRef } from 'react';
import { Icon } from '../../components/Icon';
import { trapTab, useBackdropClose, useDialogFocus } from '../../hooks/useDialog';
import { APP_NAME, APP_VERSION, AUTHOR, HOME_URL, LICENSE_NAME, REPO_URL } from '../../meta';
import u from '../upload/UploadDialog.module.css';
import s from './AboutDialog.module.css';
import { useAboutRequest } from './shellNotices';

export const HOME_LABEL = new URL(HOME_URL).host;

// 앱 루트(라우트 밖)에 하나 둔다: 로그인 화면에서 메뉴 "정보"를 눌러도 열린다
export function AboutHost() {
  const about = useAboutRequest();
  return about.isOpen ? <AboutDialog onClose={about.close} /> : null;
}

// 데스크톱 메뉴 "정보". 기본 About 창은 링크를 누를 수 없어 앱 안에서 그린다. 링크는 셸이 기본 브라우저로 연다 (target=_blank)
export function AboutDialog({ onClose }: { onClose: () => void }) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  useDialogFocus(dialogRef, onClose);
  // 첫 링크가 아니라 기본 동작(닫기)에 포커스를 둔다. 연 요소로 되돌리는 것은 useDialogFocus 가 맡는다
  useEffect(() => closeRef.current?.focus(), []);
  const backdrop = useBackdropClose(onClose);
  return (
    <div className={u.backdrop} role="presentation" {...backdrop}>
      <div ref={dialogRef} className={`${u.dialog} ${s.dialog}`} role="dialog" aria-modal="true" aria-labelledby="about-title" onClick={(e) => e.stopPropagation()} onKeyDown={trapTab}>
        <div className={s.body}>
          <span className={s.logo}><Icon name="swap" size={40} /></span>
          <h2 id="about-title">{APP_NAME}</h2>
          <p className={s.version}>v{APP_VERSION}</p>
          <p className={s.credit}>Created by {AUTHOR} · {LICENSE_NAME}</p>
          <div className={s.links}>
            <a className={`${u.btn} ${s.link}`} href={HOME_URL} target="_blank" rel="noopener noreferrer"><Icon name="home" />{HOME_LABEL}</a>
            <a className={`${u.btn} ${s.link}`} href={REPO_URL} target="_blank" rel="noopener noreferrer"><Icon name="github" />GitHub</a>
          </div>
        </div>
        <footer className={u.foot}>
          <button ref={closeRef} type="button" className={u.btn} onClick={onClose}>닫기</button>
        </footer>
      </div>
    </div>
  );
}
