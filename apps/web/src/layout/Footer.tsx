import { Icon } from '../components/Icon';
import { HOME_LABEL } from '../features/desktop/AboutDialog';
import { useUpdateVersion } from '../features/desktop/shellNotices';
import { APP_VERSION, AUTHOR, HOME_URL, REPO_URL } from '../meta';
import s from './Footer.module.css';

export function Footer() {
  const update = useUpdateVersion();
  return (
    <footer className={s.footer}>
      <span className={s.version}>v{APP_VERSION}</span>
      <span aria-hidden="true">·</span>
      <span>Created by {AUTHOR}</span>
      <span aria-hidden="true">·</span>
      <a className={s.iconLink} href={HOME_URL} target="_blank" rel="noopener noreferrer" aria-label={HOME_LABEL} title={HOME_LABEL}><Icon name="home" size={15} /></a>
      <a className={s.iconLink} href={REPO_URL} target="_blank" rel="noopener noreferrer" aria-label="GitHub" title="GitHub"><Icon name="github" size={15} /></a>
      {update && (
        <a className={s.update} href={`${REPO_URL}/releases/tag/desktop-v${update}`} target="_blank" rel="noopener noreferrer">새 버전 v{update}</a>
      )}
    </footer>
  );
}
