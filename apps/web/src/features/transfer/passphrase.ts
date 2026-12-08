// 내보내기·가져오기 파일 암호 규칙 (서버와 같은 값. 서버도 다시 검사한다)
export const MIN_PASSPHRASE_LENGTH = 8;
export const MAX_PASSPHRASE_LENGTH = 1024;
export const PASSPHRASE_NOTICE = '암호는 파일과 다른 경로로 전달하세요. 잊으면 이 파일은 열 수 없습니다.';
// 공백을 뺀 출력 가능 ASCII (영문 대소문자·숫자·특수기호)
export const PASSPHRASE_PATTERN = /^[\x21-\x7E]+$/;
export const PASSPHRASE_CHARSET_HINT = '암호는 영문 대소문자·숫자·특수기호만 쓸 수 있습니다';
