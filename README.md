# AI Quota Widget

ローカル PC に導入されている AI 開発ツール・デスクトップアプリの使用量（クォータ）を、外部サーバーやブラウザ拡張機能なしで監視できる、完全ローカル完結型・ウルトラコンパクトなデスクトップウィジェットです。

Tauri v2 + React + TypeScript + Rust で構築されており、Windows / Linux / macOS に対応します。

![AI Quota Widget](docs/screenshot.png)

## 主な特徴

- **完全ローカル完結・プライバシー優先**: 外部 Hub サーバー、ブラウザ拡張機能、テレメトリ送信は一切不要です。
- **プロバイダー自動検出（Auto-Discovery）**: 起動時および設定画面からローカル PC のツール・CLI・アプリデータをスキャンし、導入済みのプロバイダーのみ自動で有効化します（手動 ON/OFF 切替も可能）。
- **プラグイン拡張構造（`UsageProvider` トレイト）**: Rust 側で疎結合なプロバイダートレイトを定義しており、新しい AI ツールを 1 モジュール追加するだけで拡張できます。
- **ウルトラコンパクト UI**: 既定幅 348px（コンパクト 90% / 標準 100% / 大きめ 115% の 3 段階サイズ切替対応）で全プロバイダー共通の固定トラック CSS Grid を採用。ラベル省略（`...`）や折り返し、不要なスクロールバーを出さず、アイコン・ラベル・リング/バー・`%`・残り時間の縦ラインを揃えて表示します。
- **受動トリガーと BAN 対策**: 固定間隔ポーリングを行わず、ローカルのプロセス稼働や状態ファイル更新を契機として、OS CSPRNG による多段ロングテール有機クールダウン（高頻度 5〜15 分中心 / 標準 10〜30 分中心 / 控えめ 30〜90 分中心の 3 プロファイル、秒単位の非量子化、15% のためらい遅延、4〜32 秒の右裾ジッター、連続同間隔を崩す反周期ガード、プロバイダー間の 60〜180 秒デシンク、使用率変化なし時の適応バックオフ）で実行します。オプトイン（既定 OFF）の自動バックグラウンド同期を有効にすると、ログイン済み WebView セッションを使って非表示ウィンドウで 1 回だけ同期し、取得後またはタイムアウト時に即座にウィンドウを閉じます。
- **権限分離された内蔵 WebView 同期**: 外部 URL 専用の `sync-webview` / `bg-sync-webview` ウィンドウを用意しています。Tauri v2 の Capability により、許可オリジン（`gemini.google.com`, `muse.ai`, `antigravity.google.com`）からのスナップショット送信コマンド 1 つのみに厳格制限されています。
- **OS Keyring による機密管理**: 資格情報やトークンを扱う場合は OS ネイティブの資格情報ストア（Windows Credential Manager / Linux Secret Service / macOS Keychain）のみに保存し、平文ファイルやログへは出力しません。

## 対応プロバイダー

| プロバイダー | 自動検出対象 | 取得方式 | 表示メトリクス |
| :--- | :--- | :--- | :--- |
| **Antigravity** | `agy` / `agy-quota` / `antigravity-usage` CLI、デスクトップアプリ、状態ディレクトリ | `agy` CLI（`-p "/quota"` / `usage --json` / `usage`）を優先実行し、CLI 未導入環境や手動同期では内蔵 WebView（`antigravity.google.com/remote` の `Settings -> Usage`）および手動貼り付けにも対応 | `G 5h`, `G 7d`, `C 5h`, `C 7d` |
| **Gemini** | Gemini デスクトップアプリ、`gemini` CLI、ローカルデータ | 権限分離済み内蔵 WebView による明示的セッション同期（SPA 検知） / 手動テキスト貼り付け | `5h`, `7d` |
| **Muse** | ローカルアプリ / CLI / WebView 連携セッション | 権限分離済み内蔵 WebView による明示的セッション同期（SPA 検知） / 手動テキスト貼り付け | `7d`（追加トークンは有値時のみコンパクト表示） |

## アーキテクチャ

```mermaid
flowchart TD
    subgraph UI["Tauri WebViews"]
        Main["main window (Ultra-Compact / Detail UI)"]
        Settings["settings window (Auto-Discovery & Config)"]
        SyncWV["sync-webview (Isolated: gemini.google.com / muse.ai only)"]
    end

    subgraph Core["Rust Backend (src-tauri)"]
        Cmd["Privileged Tauri Commands (main / settings only)"]
        Submit["submit_webview_snapshot (Origin-verified single command)"]
        Registry["ProviderRegistry (UsageProvider trait)"]
        Parser["Quota Parser & Normalizer (Used % / Short Reset)"]
        Watcher["Passive Activity Watcher (Process & Local mtime)"]
        Cooldown["CSPRNG Multi-Regime Cooldown & Dedup Guard"]
        Keyring["OS Keyring Store"]
        Cache["Local Private Config & Snapshot Cache"]
    end

    subgraph Local["Local Machine"]
        CLI["Antigravity CLI (agy -p /quota)"]
        Procs["Local AI Processes & State Dirs"]
    end

    Main --> Cmd
    Settings --> Cmd
    SyncWV -->|"Allowlisted command only"| Submit
    Submit --> Parser
    Cmd --> Registry
    Cmd --> Keyring
    Watcher --> Procs
    Watcher --> Cooldown
    Cooldown --> Registry
    Registry --> CLI
    Registry --> Parser
    Parser --> Cache
    Cache -->|"usage-updated event"| Main
```

## インストール（GitHub Releases）

ビルド済みのデスクトップパッケージを [GitHub Releases](../../releases) からダウンロードして導入できます。

- **Windows**: `AI Quota Widget_<version>_x64-setup.exe`（NSIS インストーラー）または `.msi` を実行してインストールします。WebView2 Runtime が必要です（Windows 11 は標準搭載）。
- **Linux**: 環境に合わせて `.AppImage`（実行権限を付与して起動）、`.deb`（Ubuntu / Debian）、または `.rpm`（Fedora 等）を利用します。
- **macOS**: Apple Silicon 向け（`aarch64`）または Intel 向け（`x64`）の `.dmg` を開き、`AI Quota Widget.app` を `Applications` フォルダへ配置します。

## 開発者向けセットアップ手順

### 前提環境

- Node.js 20 以上 / pnpm 10 以上
- Rust (stable toolchain)
- Tauri v2 の OS 別前提ライブラリ
  - **Windows**: WebView2 Runtime / Visual Studio C++ Build Tools
  - **Linux (Ubuntu / Debian)**:
    ```bash
    sudo apt-get update
    sudo apt-get install -y \
      build-essential curl wget file libxdo-dev libssl-dev \
      libayatana-appindicator3-dev librsvg2-dev \
      libwebkit2gtk-4.1-dev libdbus-1-dev pkg-config
    ```
  - **macOS**: Xcode Command Line Tools

### インストールと開発起動

```bash
pnpm install
pnpm tauri dev
```

### テストとビルド

```bash
# フロントエンド型チェック・ユニットテスト・本番ビルド
pnpm typecheck
pnpm test
pnpm build

# Rust チェック・ユニットテスト
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml

# デスクトップアプリバンドル生成
pnpm tauri build
```

### 自動リリース（GitHub Actions）

`package.json` / `src-tauri/tauri.conf.json` / `src-tauri/Cargo.toml` のバージョンを更新したうえで `v*` タグをプッシュすると、`.github/workflows/release.yml` が Windows / Linux / macOS 向けバンドルをビルドし、GitHub Releases にドラフトとして自動添付します。

```bash
git tag v0.1.0
git push origin v0.1.0
```

## セキュリティ設計

1. **Tauri v2 Capability 分離**:
   - `src-tauri/capabilities/default.json` は `main` と `settings` ウィンドウのみに適用されます。
   - `src-tauri/capabilities/sync-webview.json` は `sync-webview` 専用で、許可リモート URL（`https://gemini.google.com/*`, `https://muse.ai/*`, `https://*.muse.ai/*`）および許可コマンド（`submit_webview_snapshot` のみ）を最小権限で定義しています。
   - Rust 側でもウィンドウラベルと実 URL オリジンを二重検証します。
2. **BAN 対策**:
   - 固定周期ポーリングを廃止し、実稼働またはローカル状態変化の検知時のみ OS CSPRNG による多段有機クールダウンを通して実行します。
   - ウィンドウ上でのカウントダウン更新（30 秒間隔）は完全にローカル時刻計算のみで完結し、ネットワーク通信を発生させません。
3. **コンソール非表示実行**:
   - Windows 環境でバックグラウンドから CLI を呼び出す際は `CREATE_NO_WINDOW`（`0x08000000`）を付与し、コマンドプロンプトの点滅を抑止します。

## ライセンス

[MIT License](LICENSE)
