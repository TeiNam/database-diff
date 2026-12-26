<div align="center">

<img src="apps/desktop/src-tauri/icons/128x128@2x.png" alt="Database Diff のロゴ" width="96">

# Database Diff

**2つのDBスキーマの違いを確認し、適用するDDLまで手に入れる**

[![Release](https://img.shields.io/github/v/release/TeiNam/database-diff)](https://github.com/TeiNam/database-diff/releases/latest)
[![License: PolyForm Noncommercial or Internal Use](https://img.shields.io/badge/license-PolyForm%20Noncommercial%20%7C%20Internal%20Use-orange)](#ライセンス)
[![Platform: Docker, macOS on Apple Silicon, Windows x64](https://img.shields.io/badge/platform-Docker%20%7C%20macOS%20arm64%20%7C%20Windows%20x64-lightgrey)](#quick-start)

![Rust](https://img.shields.io/badge/Rust-1.100-000000?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-19.3-61DAFB?logo=react&logoColor=black)
![Tauri](https://img.shields.io/badge/Tauri-2.13-24C8DB?logo=tauri&logoColor=white)
![MySQL](https://img.shields.io/badge/MySQL-8.0%20%7C%208.4-4479A1?logo=mysql&logoColor=white)
![PostgreSQL](https://img.shields.io/badge/PostgreSQL-13--18-4169E1?logo=postgresql&logoColor=white)

[![Buy Me A Coffee](https://img.shields.io/badge/Buy%20Me%20A%20Coffee-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/teinam)

[Quick Start](#quick-start) · [デスクトップアプリ](#デスクトップアプリ) · [対応DB](#対応db) · [ドキュメント](#ドキュメント) · [リリース](https://github.com/TeiNam/database-diff/releases)

[English](README.md) · [한국어](README.ko.md) · **日本語**

<img src="docs/assets/demo.gif" alt="サンプルのショップスキーマで v1 と v2 を選ぶと、追加1件と変更3件のテーブルが表示される。orders テーブルの差分を左右に並べて確認し、DDL タブで v1 から v2 への ALTER 文と、元に戻す文を見る流れ" width="800">

</div>

Database Diff は、抽出した MySQL・PostgreSQL のスキーマをバージョンとして保存し、任意の2つを比較して、一方をもう一方に変える DDL を生成します。
リリース間やステージングと本番の間で実際に何が変わったのかを、DB に触れる前に確かめたい DBA と開発者のためのツールです。

## できること

- **ダンプを目で見比べなくて済みます。** 変わったオブジェクトを一覧にまとめ、それぞれを左右並び、統合、表形式の差分で確認できます。
- **元に戻す手順も手に入ります。** 比較のたびに双方向の DDL が出るので、デプロイ前にロールバック用スクリプトを用意できます。
- **勝手に実行しません。** DDL は表示、コピー、ダウンロードのみで、DB には実行しません。安全に生成できない変更は、理由を添えたコメントとして残します。
- **名前の変更は名前の変更として扱います。** 提案されたテーブルやカラムの名前変更を確定すると、削除と追加ではなく、名前を変える DDL になります。
- **DDL を実際のサーバーで検証しています。** CI が、生成した DDL を MySQL 8.0・8.4 と PostgreSQL 13・17・18 で実行します。
- **アカウントのない人とも共有できます。** 比較結果を、どこでも開ける1つの HTML ファイルに書き出せます。アプリ内では admin、dba、閲覧専用の viewer が同じ履歴を共有します。

> [!NOTE]
> アプリの画面は韓国語のみです。以下ではボタン名を韓国語で示し、訳を添えています。

## Quick Start

Docker が必要です。1台の PC で使うなら、Docker もアカウントも要らない[デスクトップアプリ](#デスクトップアプリ)があります。

**1. サーバーを起動し、最初の管理者を作成します。** 2つ目のコマンドがパスワードを尋ねます。

```bash
docker run -d --name database-diff -p 127.0.0.1:3000:3000 \
  -e COOKIE_SECURE=false -v database-diff-data:/data \
  ghcr.io/teinam/database-diff:latest
docker exec -it database-diff tdm-server create-admin admin
```

http://127.0.0.1:3000 を開き、`admin` でログインします。

**2. スキーマを抽出します。** [td-export](https://github.com/TeiNam/rdbms-table-definer/releases) を使います。パスワードと省略した項目は実行時に尋ねられ、`shop(db.example.com).sql` ができます。

```bash
td-export --output sql --db-type mysql --endpoint db.example.com --user readonly --target-db shop
```

**3. 업로드**(アップロード)ボタンでファイルを登録します。スキーマが変わったら、もう一度抽出してアップロードします。直近の2バージョンが比較され、**DDL** タブにスクリプトが表示されます。

手元に DB がなければ、PostgreSQL のサンプルを [v1](testdata/pg/td-export-0.1.59/pg18/v1)、[v2](testdata/pg/td-export-0.1.59/pg18/v2) の順にアップロードしてみてください。各フォルダーの `public(…).sql` です。

この設定では自分のマシンからしか接続できません。ネットワークに公開する前に、[サーバーの運用](docs/server.md)(英語・韓国語)に従って HTTPS プロキシを前段に置いてください。

## デスクトップアプリ

同じアプリを専用ウィンドウで動かし、データは自分の PC に保存します。[最新リリース](https://github.com/TeiNam/database-diff/releases/latest)からダウンロードします。

| OS | ファイル |
|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` |

インストーラーは署名されていないため、初回起動時に OS が警告します。macOS では**システム設定 > プライバシーとセキュリティ > このまま開く**、Windows では**詳細情報 > 実行**を選びます。信頼できるネットワークなら同僚と共有することもできます。どちらも[デスクトップアプリの文書](docs/desktop.md)(英語・韓国語)で説明しています。

## 使い方の流れ

<img src="docs/assets/workflow.ja.svg" alt="td-export で自分の DB のスキーマを抽出し、.sql ファイルをアップロードする。Database Diff がバージョンとして保存し(同じ内容なら省略)、任意の2バージョンを比較する。名前が変わった場合は人が確定し、確定しなければ削除と追加として扱う。適用用と復元用の DDL を生成する。人が手動確認コメントも含めて DDL を確認し、自分で実行し、再び抽出して次のバージョンへ進む。" width="800">

MySQL では再抽出を省くこともできます。保存済みのバージョンに ALTER スクリプトを貼り付けると、次のバージョンを計算して作成します。[ALTER の適用](docs/apply-alter.md)(英語・韓国語)を参照してください。

## 対応DB

| | MySQL 8.0, 8.4 | PostgreSQL 13–18 |
|---|---|---|
| 入力 | td-export 0.1.15+ の `.sql`、または一部の情報が欠ける `.md` | td-export 0.1.54+ の `.sql`。DROP 文も SQL で得るには 0.1.61+ |
| 比較する | テーブル、カラム、インデックス、キー、ビュー、パーティション、関数、プロシージャ | 左の項目に加えて、マテリアライズドビュー、シーケンス、型、拡張 |
| 比較しない | トリガー、イベント | トリガー、RLS ポリシー、権限 |
| ALTER スクリプト、AWS DMS マッピング | 対応 | 非対応 |

MySQL のバージョンと PostgreSQL のバージョンは比較できません。ファイル内の定義はそのまま DDL に入るため、信頼できるファイルだけをアップロードしてください。全項目は[比較の範囲と制限](docs/comparison.md)(英語・韓国語)にあります。

## ドキュメント

最後の1つを除き、英語版と韓国語版があります。日本語版はありません。

- [比較の範囲と制限](docs/comparison.md): 入力ファイル、PostgreSQL の詳細、手動確認が必要な場合
- [ALTER の適用](docs/apply-alter.md): 受け付ける文と制限
- [Database のエクスポートとインポート](docs/export-import.md): 暗号化したファイルで別の環境へ移す
- [サーバーの運用](docs/server.md): Docker Compose、ローカルビルド、バックアップ、アップグレード、権限
- [サーバー設定と API](crates/tdm-server/README.md): 環境変数、リバースプロキシ、エンドポイント
- [開発](docs/development.md): プロジェクト構成、テスト、リリース
- [0.1.x サーバーとの違い](docs/server-0.2-differences.md)(韓国語のみ)

## コントリビュート

バグ報告や提案は [Issues](https://github.com/TeiNam/database-diff/issues) へお寄せください。コードのビルドやテストは[開発文書](docs/development.md)から始めてください。

## ライセンス

Copyright (c) 2026 teinam. 用途に合うライセンスを1つ選んで利用できます。

- [PolyForm Noncommercial 1.0.0](LICENSE): 個人利用、学習、学校・慈善団体・政府機関での利用を含む、あらゆる非商用目的。同じ条件で再配布できます。
- [PolyForm Internal Use 1.0.0](LICENSE-INTERNAL-USE): 会社の内部業務での利用と、そのための改変。配布はできません。

どちらのライセンスでも、販売したり、有料の製品やサービスとして他者に提供したりすることはできません。その場合は[作者にお問い合わせ](https://github.com/TeiNam)ください。法的効力は英語の原文にのみあります。
