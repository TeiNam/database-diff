# 데스크톱 앱

[English](desktop.md) · **한국어** · [README 로 돌아가기](../README.ko.md)

데스크톱 앱은 같은 서버와 웹을 PC 한 대에서 자체 창으로 실행합니다. Docker나 Node.js가 필요 없고 로그인하지 않습니다. 창은 늘 `127.0.0.1`의 로컬 admin으로 열립니다. 데이터는 그 PC에 남습니다([데이터 폴더](#데이터-폴더) 참고). [서버를 켜 둔](#서버-켜기) 동안에는 같은 네트워크의 동료도 쓸 수 있습니다.

## 내려받기와 첫 실행

[GitHub Releases](https://github.com/TeiNam/database-diff/releases)의 `desktop-vX.Y.Z` Release에서 설치 파일을 내려받습니다. 서버판 버전 `vX.Y.Z`(Docker 이미지)와 같은 커밋으로 빌드하며, 이 Release가 latest입니다. 설치 파일에 서명이 없어 처음 실행할 때 OS가 경고합니다.

| OS | 파일 | 처음 실행 |
|---|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` | dmg를 열고 **Database Diff**를 응용 프로그램(Applications) 폴더로 끌어 놓습니다. 처음에는 macOS가 열지 않습니다. 경고를 닫고 **시스템 설정 > 개인정보 보호 및 보안**에서 Database Diff 안내 옆의 **그래도 열기**를 누르세요(열려고 한 뒤 약 1시간 동안 보입니다). 또는 `xattr -dr com.apple.quarantine "/Applications/Database Diff.app"`을 한 번 실행합니다 |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` | SmartScreen의 **Windows의 PC 보호** 창에서 **추가 정보**를 누른 뒤 **실행**을 누릅니다. 스마트 앱 컨트롤(Smart App Control)이 켜진 PC에서는 설치 파일이 막히고, 앱별로 허용할 방법이 없습니다. 현재 사용자에게만 설치하므로 관리자 권한이 필요 없습니다 |

Windows 앱에는 Microsoft Edge WebView2 런타임이 필요합니다. Windows 11과 업데이트된 대부분의 Windows 10에는 이미 있고, 없으면 설치 파일이 내려받습니다(인터넷 연결 필요). 인터넷이 안 되는 PC에서는 먼저 [developer.microsoft.com/microsoft-edge/webview2](https://developer.microsoft.com/microsoft-edge/webview2/)의 **Evergreen Standalone Installer**(x64)로 WebView2를 설치하세요.

## 서버 켜기

서버를 켜기 전에는 이 PC에서만 앱에 접속할 수 있습니다. 네트워크에 공유하려면 상단의 **서버**를 누르고 포트(기본 3000)를 정한 뒤 **켜기**를 누릅니다. 켜지면 네트워크 인터페이스마다 접속 주소가 보입니다. 다른 사람은 **계정 관리**에서 만든 계정으로 로그인합니다. 계정 관리는 서버가 켜져 있을 때만 상단에 보입니다. 여기서 admin 계정은 만들 수 없고, admin은 네트워크로 로그인할 수 없습니다.

> **위험**: 서버는 암호화되지 않은 HTTP를 씁니다. 같은 네트워크의 누구나 로그인 화면에 접속할 수 있고, 로그인 비밀번호·세션 쿠키·`.tdm` 파일 암호·DDL이 암호화되지 않은 채 오가므로 네트워크의 다른 사람이 볼 수 있습니다. 믿을 수 있는 네트워크에서만 켜세요.

- 앱은 늘 서버가 꺼진 채로 시작합니다. 서버를 끄거나 앱을 끝내면 포트가 닫히고 모든 사람이 로그아웃됩니다.
- 서버가 켜져 있으면 창을 닫아도 앱이 메뉴 막대(macOS)나 알림 영역(Windows)에 남고, **열기**·**서버 끄기**·**종료** 메뉴가 있습니다. 서버가 꺼져 있으면 창을 닫을 때 앱도 끝납니다. 창이 없을 때 **서버 끄기**를 눌러도 앱이 끝납니다.
- 방화벽: 서버를 처음 켤 때 Windows Defender 방화벽이 앱을 허용할지 묻습니다. 개인 네트워크에서 허용하세요. 관리자 권한이 필요하고, 회사 정책이 막을 수 있습니다. macOS는 방화벽이 켜져 있을 때만 묻고, 업데이트한 뒤 다시 물을 수 있습니다. 서버가 꺼져 있는 동안에는 `127.0.0.1`에만 열어 두므로 확인 창이 뜨지 않습니다.

## 데이터 폴더

| OS | 폴더 |
|---|---|
| macOS | `~/Library/Application Support/io.github.teinam.database-diff-manager/` |
| Windows | `%LOCALAPPDATA%\io.github.teinam.database-diff-manager\` |

폴더에는 데이터베이스(`tdm.db`), 설정(`desktop.json`: 서버 포트와 로컬 포트), 로그(`logs/`)가 있습니다. 데이터를 백업하려면 앱을 끝낸 뒤 `tdm.db`를 복사하고, `tdm.db-wal`·`tdm.db-shm`이 있으면 함께 복사하세요. 최근 변경이 `tdm.db-wal`에 남아 있을 수 있습니다. 데스크톱 앱에는 백업 명령이 없습니다.

앱이 뜨지 않으면 `<데이터 폴더>/logs/tdm.<UTC 날짜>.log`를 보세요. 로그 파일 날짜는 UTC입니다. 날마다 UTC 0시에 새 파일을 만들고 최근 7개만 남깁니다.

macOS에서는 앱에서 내려받은 파일을 묻지 않고 다운로드 폴더에 저장하고, 같은 이름의 파일이 있으면 이름에 ` (1)` 같은 번호를 붙입니다.
