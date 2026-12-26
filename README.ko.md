<div align="center">

<img src="apps/desktop/src-tauri/icons/128x128@2x.png" alt="Database Diff 로고" width="96">

# Database Diff

**두 DB 스키마의 차이를 보고, 그대로 적용할 DDL 까지 받는다**

[![Release](https://img.shields.io/github/v/release/TeiNam/database-diff)](https://github.com/TeiNam/database-diff/releases/latest)
[![License: PolyForm Noncommercial or Internal Use](https://img.shields.io/badge/license-PolyForm%20Noncommercial%20%7C%20Internal%20Use-orange)](#라이선스)
[![Platform: Docker, macOS on Apple Silicon, Windows x64](https://img.shields.io/badge/platform-Docker%20%7C%20macOS%20arm64%20%7C%20Windows%20x64-lightgrey)](#quick-start)

![Rust](https://img.shields.io/badge/Rust-1.100-000000?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-19.3-61DAFB?logo=react&logoColor=black)
![Tauri](https://img.shields.io/badge/Tauri-2.13-24C8DB?logo=tauri&logoColor=white)
![MySQL](https://img.shields.io/badge/MySQL-8.0%20%7C%208.4-4479A1?logo=mysql&logoColor=white)
![PostgreSQL](https://img.shields.io/badge/PostgreSQL-13--18-4169E1?logo=postgresql&logoColor=white)

[![Buy Me A Coffee](https://img.shields.io/badge/Buy%20Me%20A%20Coffee-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/teinam)

[Quick Start](#quick-start) · [데스크톱 앱](#데스크톱-앱) · [지원 DB](#지원-db) · [문서](#문서) · [릴리스](https://github.com/TeiNam/database-diff/releases)

[English](README.md) · **한국어** · [日本語](README.ja.md)

<img src="docs/assets/demo.gif" alt="예시 쇼핑몰 스키마의 v1 과 v2 를 고르면 추가된 테이블 1개와 바뀐 테이블 3개가 나온다. orders 테이블의 차이를 나란히 본 뒤 DDL 탭에서 v1 에서 v2 로 가는 ALTER 문과 되돌리는 문장을 확인하는 과정" width="800">

</div>

Database Diff 는 추출한 MySQL·PostgreSQL 스키마를 버전으로 쌓아 두고, 아무 두 버전이나 비교해 한쪽을 다른 쪽으로 바꾸는 DDL 을 만든다.
두 릴리스 사이나 스테이징과 운영 사이에 실제로 무엇이 달라졌는지, DB 를 건드리기 전에 확인해야 하는 DBA 와 개발자를 위해 만들었다.

## 무엇이 좋은가

- **덤프 두 개를 눈으로 대조하지 않는다.** 바뀐 객체만 요약해 보여 주고, 하나씩 열면 나란히 보기·합쳐 보기·표 보기로 비교한다.
- **되돌리는 길도 함께 받는다.** 비교할 때마다 양방향 DDL 이 나오므로 배포 전에 롤백 스크립트가 준비된다.
- **몰래 실행하는 것이 없다.** DDL 을 보여 주고 복사·다운로드만 하며 DB 에 실행하지 않는다. 안전하게 만들 수 없는 변경은 이유를 적은 주석으로 남긴다.
- **이름 변경은 이름 변경으로 처리한다.** 제안된 테이블·컬럼 이름 변경을 확정하면, 지우고 새로 만드는 대신 이름을 바꾸는 DDL 이 나온다.
- **DDL 을 실제 서버에서 검증한다.** CI 가 생성한 DDL 을 MySQL 8.0·8.4 와 PostgreSQL 13·17·18 에서 실행해 본다.
- **계정이 없는 사람과도 공유한다.** 비교 결과를 어디서나 열리는 HTML 파일 하나로 내보낸다. 앱 안에서는 admin·dba·읽기 전용 viewer 가 같은 이력을 본다.

> [!NOTE]
> 앱 화면은 한국어로만 제공한다.

## Quick Start

Docker 가 필요하다. PC 한 대에서 혼자 쓴다면 Docker 도 계정도 필요 없는 [데스크톱 앱](#데스크톱-앱)이 있다.

**1. 서버를 띄우고 첫 관리자를 만든다.** 두 번째 명령이 비밀번호를 묻는다.

```bash
docker run -d --name database-diff -p 127.0.0.1:3000:3000 \
  -e COOKIE_SECURE=false -v database-diff-data:/data \
  ghcr.io/teinam/database-diff:latest
docker exec -it database-diff tdm-server create-admin admin
```

http://127.0.0.1:3000 을 열고 `admin` 으로 로그인한다.

**2. 스키마를 추출한다.** [td-export](https://github.com/TeiNam/rdbms-table-definer/releases) 를 쓴다. 비밀번호와 빠뜨린 항목은 실행하면 물어보고, `shop(db.example.com).sql` 파일을 만든다.

```bash
td-export --output sql --db-type mysql --endpoint db.example.com --user readonly --target-db shop
```

**3. 업로드** 버튼으로 파일을 올린다. 스키마가 바뀌면 다시 추출해 올린다. 그러면 최근 두 버전을 비교해 보여 주고, **DDL** 탭에 스크립트가 나온다.

당장 쓸 DB 가 없으면 PostgreSQL 예시 파일을 [v1](testdata/pg/td-export-0.1.59/pg18/v1), [v2](testdata/pg/td-export-0.1.59/pg18/v2) 순서로 올려 본다. 각 폴더의 `public(…).sql` 이다.

이 설정은 내 컴퓨터에서만 접속된다. 네트워크에 열기 전에 [서버 운영](docs/server.ko.md)을 보고 HTTPS 프록시를 앞에 둔다.

## 데스크톱 앱

같은 앱을 자체 창으로 실행하고 데이터는 내 PC 에 둔다. [최신 릴리스](https://github.com/TeiNam/database-diff/releases/latest)에서 내려받는다.

| OS | 파일 |
|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` |

설치 파일에 서명이 없어 처음 실행할 때 OS 가 경고한다. macOS 는 **시스템 설정 > 개인정보 보호 및 보안 > 그래도 열기**, Windows 는 **추가 정보 > 실행**을 누른다. 믿을 수 있는 네트워크에서는 동료와 함께 쓸 수도 있다. 둘 다 [데스크톱 앱 문서](docs/desktop.ko.md)에 자세히 있다.

## 동작 흐름

<img src="docs/assets/workflow.ko.svg" alt="td-export 로 내 DB 의 스키마를 추출해 .sql 파일을 올린다. Database Diff 가 버전으로 저장하고(내용이 같으면 생략) 아무 두 버전이나 비교한다. 이름이 바뀌었으면 사람이 확정하고, 확정하지 않으면 삭제 후 추가로 본다. 적용용과 되돌리기용 DDL 을 만든다. 사람이 수동 확인 주석까지 검토해 직접 실행하고, 다시 추출해 다음 버전으로 올린다." width="800">

MySQL 은 다시 추출하지 않아도 된다. 저장된 버전에 ALTER 스크립트를 붙여 넣으면 다음 버전을 계산해 만든다. [ALTER 적용](docs/apply-alter.ko.md)을 참고한다.

## 지원 DB

| | MySQL 8.0, 8.4 | PostgreSQL 13–18 |
|---|---|---|
| 입력 | td-export 0.1.15+ `.sql`, 또는 일부 정보가 빠지는 `.md` | td-export 0.1.54+ `.sql`. DROP 문까지 SQL 로 받으려면 0.1.61+ |
| 비교함 | 테이블, 컬럼, 인덱스, 키, 뷰, 파티션, 함수, 프로시저 | 왼쪽 항목에 더해 머티리얼라이즈드 뷰, 시퀀스, 타입, 확장 |
| 비교하지 않음 | 트리거, 이벤트 | 트리거, RLS 정책, 권한 |
| ALTER 스크립트, AWS DMS 매핑 | 지원 | 미지원 |

MySQL 버전과 PostgreSQL 버전은 서로 비교할 수 없다. 파일 속 정의가 그대로 DDL 에 들어가므로 믿을 수 있는 파일만 올린다. 전체 목록은 [비교 범위와 한계](docs/comparison.ko.md)에 있다.

## 문서

마지막 문서만 빼고 모두 한국어와 영어로 있다.

- [비교 범위와 한계](docs/comparison.ko.md): 입력 파일, PostgreSQL 세부 사항, 수동 확인이 필요한 경우
- [ALTER 적용](docs/apply-alter.ko.md): 받는 문장과 한계
- [Database 내보내기·가져오기](docs/export-import.ko.md): 암호화한 파일로 설치본 사이에서 옮기기
- [서버 운영](docs/server.ko.md): Docker Compose, 로컬 빌드, 백업, 업그레이드, 권한
- [서버 설정과 API](crates/tdm-server/README.ko.md): 환경 변수, 리버스 프록시, 엔드포인트
- [개발](docs/development.ko.md): 프로젝트 구조, 테스트, 릴리스
- [0.1.x 서버와 다른 점](docs/server-0.2-differences.md) (한국어만)

## 기여

버그와 제안은 [Issues](https://github.com/TeiNam/database-diff/issues)에 남긴다. 코드를 빌드하거나 테스트하려면 [개발 문서](docs/development.ko.md)부터 읽는다.

## 라이선스

Copyright (c) 2026 teinam. 용도에 맞는 라이선스 하나를 골라 쓴다.

- [PolyForm Noncommercial 1.0.0](LICENSE): 개인 사용, 학습, 학교·자선 단체·정부 기관의 사용을 포함한 모든 비상업적 목적. 같은 조건으로 나눠 줄 수 있다.
- [PolyForm Internal Use 1.0.0](LICENSE-INTERNAL-USE): 회사 내부 업무에 쓰고, 그 목적으로 고치는 것. 배포할 수는 없다.

어느 쪽으로도 팔거나 유료 제품·서비스로 남에게 제공할 수 없다. 그런 용도는 [작성자에게 문의](https://github.com/TeiNam)한다. 법적 효력은 영어 원문에만 있다.
