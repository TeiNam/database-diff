// 내보내기·가져오기 파일 암호 규칙 (서버와 같은 값. 서버도 다시 검사한다)
export const MIN_PASSPHRASE_LENGTH = 8;
export const MAX_PASSPHRASE_LENGTH = 1024;
export const PASSPHRASE_NOTICE = '암호는 파일과 다른 경로로 전달하세요. 잊으면 이 파일은 열 수 없습니다.';
// 공백을 뺀 출력 가능 ASCII (영문 대소문자·숫자·특수기호)
export const PASSPHRASE_PATTERN = /^[\x21-\x7E]+$/;
export const PASSPHRASE_CHARSET_HINT = '암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다';

// 암호 입력의 검증 안내. 비어 있으면 아직 건드리지 않은 것이라 안내하지 않는다
export function passphraseHint(passphrase: string): string | null {
  if (passphrase === '') return null;
  if (!PASSPHRASE_PATTERN.test(passphrase)) return PASSPHRASE_CHARSET_HINT;
  return passphrase.length < MIN_PASSPHRASE_LENGTH ? `암호는 ${MIN_PASSPHRASE_LENGTH}자 이상이어야 합니다` : null;
}
