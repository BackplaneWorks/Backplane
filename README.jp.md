<p align="left">
  <a href="README.md"><img src="docs/media/readme/language-en.svg" alt="English" width="92" height="28"></a>
  <a href="README.es.md"><img src="docs/media/readme/language-es.svg" alt="Español" width="92" height="28"></a>
</p>

<p align="center">
  <img src="docs/media/readme/backplane-banner.png" alt="Backplane、エージェントCADの標準">
</p>

<p align="center">
  <strong>エージェントによるハードウェア開発のためのオープンソースワークスペース。</strong><br>
  エージェントがKiCad・SolidCraft・FreeCADのファイルを編集し、あなたは基板・回路図・3D・機械設計のアセンブリをリアルタイムに確認できます。
</p>

<p align="center">
  <a href="#インストール">インストール</a> ·
  <a href="#クイックスタート">クイックスタート</a> ·
  <a href="#cad">CAD</a> ·
  <a href="#オーケストレーション">オーケストレーション</a> ·
  <a href="#仕組み">仕組み</a> ·
  <a href="#ドキュメント">ドキュメント</a> ·
  <a href="https://github.com/BackplaneWorks/Backplane/releases/latest">リリース</a>
</p>

- **好きなエージェントを選べます。** Claude Code、Codex、Grok、OpenCode、Muse Code、Antigravity、Pi、Oh My Piを一つのワークスペースで。
- **実務のCADに対応。** [Backplane KiCad](https://github.com/BackplaneWorks/Backplane_KiCad)の基板・回路図IPC APIでエージェントがKiCad経由で編集でき、埋め込みの**SolidCraft**（および任意のFreeCAD）でパラメトリック機械CADを扱えます。
- **設計の履歴とレビュー。** 基板や回路図の変更をgitにチェックポイント保存。版の比較、履歴をまたいだネット追跡、部品へのレビューコメントの固定ができます。
- **デスクトップ・Web・スマートフォン。** ネイティブGPUIデスクトップアプリ、ブラウザUI、iOS/Androidクライアントが1台ごとのハブに接続し、複数マシンをTailscale経由でペアリングできます。
- **MITライセンス。** 電気エンジニアが開発・保守しています。

<p align="center">
  <img src="docs/media/readme/royalblue-viewers-200.png" alt="Backplaneの3D・PCB・回路図ビューアに表示されたRoyalBlue54L">
</p>

## インストール

### macOS（Appleシリコン）

[`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest) をダウンロードして開き、**Backplane** を **アプリケーション** にドラッグします。ディスクイメージを取り出し、アプリケーションから **Backplane** を開きます。

### Linux と macOS の任意の CLI インストール

```sh
{ curl -fsSL https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh 2>/dev/null || wget -qO- https://github.com/BackplaneWorks/Backplane/releases/latest/download/install.sh; } | sh
```

インストール後の起動方法：
- **Linux：** `backplane` を実行（またはアプリケーションメニューから **Backplane** を起動）。
- **macOS：** `~/Applications`、Spotlight、またはLaunchpadから **Backplane** を起動。

### 全プラットフォーム一覧

| プラットフォーム | 要件 | インストール方法 |
| --- | --- | --- |
| **Linux** (`x64`, `arm64`) | glibc Linux | 上のワンライナー、または [`backplane-v*-linux-<arch>-native.tar.gz`](https://github.com/BackplaneWorks/Backplane/releases/latest) をそのまま展開 |
| **macOS** (`arm64`) | Appleシリコン（M1以降）、macOS 13以降（KiCadは15以降） | [`backplane-v<version>-darwin-arm64.dmg`](https://github.com/BackplaneWorks/Backplane/releases/latest) |
| **Windows** (`x64`、実験段階) | Windows 10/11 + Git for Windows | [`Backplane-Setup.exe`](https://github.com/BackplaneWorks/Backplane/releases/latest) をダウンロードして開く（0.17.5以前：`backplane-v*-windows-x64-native.zip` をすべて展開して `backplane-gpui.exe` を実行） |
| **Android** | Android端末 | [`backplane-v*-android.apk`](https://github.com/BackplaneWorks/Backplane/releases/latest) をインストールし、**Settings → Devices** からペアリング |
| **iOS** | Xcode（ソースビルド） | ソースからビルド（[iOSビルドガイド](docs/ios-build.md)）。公開TestFlightはApp Store審査待ち |

**初回起動：** オンボーディングがインストール済みのエージェントCLIを自動検出（未導入の場合はインストール・接続を案内）し、**Backplane KiCad**を自動ダウンロードします。**SolidCraft**（`v0.79.0`）と**FreeCAD**もオンボーディングまたは **Settings → Editors** からワンクリックで導入できます。匿名の利用回数の共有は、利用可能な場合は既定でオンです。初期設定中にオフにするには **More options → Share anonymous usage → Off** を選びます。後から **Settings → About → Privacy** でも変更できます（[テレメトリ](docs/telemetry.md)）。

<details>
<summary>プラットフォーム別の補足：macOS Gatekeeperと権限、Windows導入、ヘッドレスサーバー、アンインストール</summary>

- **macOS（Appleシリコン専用・Intel Mac非対応）：**
  - Apple の Developer ID 組織登録の承認を待つ間、ビルドはアドホック署名のみで未公証です。信頼できるダウンロードが Gatekeeper にブロックされた場合は、一度 Backplane を開いてから **システム設定 → プライバシーとセキュリティ → このまま開く** を選択してください。
  - Documents・Desktop・Downloadsに初めてアクセスする際、macOSが**Backplane**への許可を求めます。拒否した場合は **システム設定 → プライバシーとセキュリティ → ファイルとフォルダ** から許可できます。
- **Windows：** `Backplane-Setup.exe` は管理者権限なしで `%LOCALAPPDATA%\Backplane` にインストールし、スタートメニューに登録（自動更新対応）してBackplaneを開きます。Authenticode未署名のため初回はSmartScreenの警告が出る場合があります（**詳細情報 → 実行**）。アンインストールはWindowsの**設定 → アプリ**から行えます。
- **ヘッドレス／サーバー導入（Linux・macOS）：** `BACKPLANE_NO_DESKTOP_APP=1` を付けてインストーラーを実行すると、ハブのみをインストールしてガード配下で起動します。
- **スマートフォン・他ブラウザのペアリング：** **Settings → Devices → Add a device** でペアリングリンク、QRコード、または短いコードを発行します。
- **詳細・アンインストール：** [docs/install.md](docs/install.md)（[macOS](docs/install.md#macos-apple-silicon)、[Windows](docs/install.md#windows-x64-experimental)、ナイトリービルドを含む）をご覧ください。

</details>

## クイックスタート

1. Backplaneを起動し、プロジェクトフォルダ（既存のKiCadプロジェクト、機械設計フォルダ、または空のフォルダ）を追加します。
2. 入力欄の下でエージェント・モデル・推論レベルを選びます。
3. タスクを依頼します。例：「回路図に3.3 VのLDOとデカップリングを追加して」「DRCを確認して修正して」「この基板用の2ピースケースを設計して」。
4. **Board**・**Schematic**・**3D**・**Mech**タブで変更をリアルタイムに確認します。部品やネットをクリックすると回路図と基板間でクロスプロービングでき、右クリックで位置情報をそのままチャットへ送れます。

<p align="center">
  <img src="docs/media/readme/agent-setup-200.png" alt="Backplaneのプロバイダー・モデル・推論レベルの選択メニュー" width="760">
</p>

## CAD

エージェントの編集に合わせてビューアがリアルタイムに更新されます。

- **Board・Schematic・3D。** 階層回路図、KiCadと同じ順序・名前のレイヤー操作、Splitビューでのクロスプロービング、設計履歴をまたいだネットカラー追跡。
- **Backplane-eCAD.** 標準では通常版の Backplane KiCad を使います。実験版の内蔵エディター（KiCad の基板・回路図エンジンを Blood に移植した KiCad ファイル互換エディター）を試すには、**Settings → Labs → Backplane-eCAD → Install** を選んで確認します。通常版と並べてインストールされます。同じ画面で **Go back to** を選ぶと通常版に戻せます。
- **Mech（SolidCraft・FreeCAD）。** デスクトップに埋め込まれた**SolidCraft**パラメトリックCAD（オンボーディングまたは **Settings → Editors** から固定版 `v0.79.0` をワンクリック導入）と、`backplane-step2glb` によるデスクトップ・Web・スマートフォンでのSTEP/GLB表示。エージェントは `solidcraft_*` MCPツールで `.sc`/`.solidcraft` 部品を編集します（`.FCStd` 向けにFreeCADも併用可能）。機械設計のみのフォルダではKiCadプロジェクト不要です（[機械設計クイックスタート](docs/mechanical.md)）。
- **履歴とレビュー。** シート・レイヤーごとの版比較、基板や回路図上へのコメント固定、**Review**タブでのBOM・ERC・DRCチェックとガーバー対ネットリスト検証。
- **スキル。** 回路図、レイアウト、フットプリント、BOM、製造出力向けの[KiStack](https://github.com/BackplaneWorks/kistack) KiCadスキルを同梱。
- **発注。** 製造仕様ファイルがあれば、**Buy it** で在庫・製造準備状況の確認から見積もり取得まで行うスレッドを開きます（[発注ガイド](docs/order.md)）。

<p align="center">
  <img src="docs/media/readme/cad/pad-workbar-detail-200.png" alt="RoyalBlue54LのJ2のパッド1と+BATTネットを回路図と基板で相互にハイライト">
</p>

<p align="center">
  <img src="docs/media/readme/cad/cm5-mech-200.png" alt="エージェントの作業と並んで、Backplaneの機械設計ビューアに表示されたケースのアセンブリ">
</p>

## オーケストレーション

プロジェクトにはスレッドがあります。エージェントは別プロバイダーのサブエージェントに委譲したり、共有ボード上で対等な[スワーム](docs/SWARM.md)として協調したり、別スレッドにメッセージを送ったりできます。**uberbot**を使えば、すべてのプロジェクト・スレッド・常駐ボットを一画面から統括できます。

デスクトップでは、スレッドのメニューで **Rename** を選ぶと、**Running** や **Waiting** でも行内でタイトルを編集できます。

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/overview.png" alt="プロジェクト・スレッド・常駐ボットを一覧できるuberbot"><br>
      <sub>プロジェクト・スレッド・ボットを横断するuberbot一覧</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/delegation.png" alt="ClaudeとGrokのサブエージェントを連携させるスレッド"><br>
      <sub>ClaudeとGrokをまたいだサブエージェント委譲</sub>
    </td>
  </tr>
</table>

### Catbots

Catbotsは継続的な仕事を担当する常駐エージェントです。Webhookや定期ルーティン、非同期の引き継ぎを行う**Mailroom**、永続的なWebアプリを配信する**Space**を備えています。

<p align="center">
  <img src="docs/media/readme/mailroom-200.png" alt="会話の一覧とメッセージを表示したcatbotのMailroom">
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/webhooks.png" alt="catbotのWebhooksタブ"><br>
      <sub>Webhookとトリガー</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/orchestration/space.png" alt="catbotのSpaceに保存されたコントロールデスク"><br>
      <sub>永続的なSpaceダッシュボード</sub>
    </td>
  </tr>
</table>

## その他の機能

- **相互参照とリンク。** 入力欄でスレッド（`>`）、ルーム（`#`）、プロジェクト（`%`）、ボット（`@`）を参照でき、ワークスペース全体でクリック可能なリンクとしてつながります。
- **インラインターミナル。** スレッド内や横ドックで対話的なTUIやシェルを直接開けます。
- **`/btw` による脇道の質問。** メインスレッドの文脈を汚さずにちょっとした確認ができます。
- **シークレット保管庫。** エージェントは `secret_run` 経由でAPIキーやトークンを名前で参照でき、値自体は見えません。
- **組み込みワークフロー。** 音声入力、スマートフォンへのプッシュ通知、スレッド内からのgit・worktree・PR操作。

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/readme/features/inline-terminal-2x.png" alt="インラインターミナルのNeovimで開いた読み取り専用ファイル"><br>
      <sub>インラインターミナルで開いたNeovim</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/readme/features/btw-autocomplete-2x.png" alt="入力欄に表示された、別の質問をするためのbtwコマンド"><br>
      <sub>入力欄の <code>/btw</code> コマンド</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/media/readme/reference-menus-200.png" alt="スレッド・ルーム・プロジェクト・ボットの参照メニュー" width="640">
</p>

## 仕組み

1台のマシンにつき1つの**Rust**製ハブ（`backplane-hub`）が `backplane` ガード（`native/guard`）配下で動作します。ハブは追記専用のイベントログ、エージェントプロセス、git/worktreeの状態、ファイル監視、ローカル補助バイナリ（`backplane-step2glb`、`backplane-browser`、`backplane-voice`）を管理します。

ネイティブデスクトップアプリ（**GPUI**、`native/gpui`）、ブラウザUI（`web/`）、ネイティブ**iOS**（SwiftUI）および**Android**（Jetpack Compose）クライアントがこのハブに接続し、複数マシン同士はTailscale経由で直接ペアリングできます。エージェントは[Backplane KiCad](https://github.com/BackplaneWorks/Backplane_KiCad)のIPCサーバー経由で基板・回路図を、SolidCraftのMCPサーバー経由で機械モデルを編集します。

## ドキュメント

| トピック | ガイド |
| --- | --- |
| **はじめに** | [インストール](docs/install.md) · [オンボーディング](docs/onboarding.md) · [設定](docs/settings.md) · [シークレット](docs/secrets.md) · [テレメトリ](docs/telemetry.md) |
| **CADと製造** | [KiCad IPC](docs/kicad-ipc.md) · [機械CAD](docs/mechanical.md) · [設計レビュー](docs/design-review.md) · [発注](docs/order.md) |
| **オーケストレーション** | [ボット・ルーム・ルーティン](docs/bots.md) · [スワーム](docs/SWARM.md) · [uberbot](docs/uber.md) · [gitとworktree](docs/git.md) · [ターミナル](docs/terminal.md) · [音声](docs/voice.md) |
| **開発** | [`AGENTS.md`](AGENTS.md) · [Hub API](docs/HUB-API.md) · [モバイルプロトコル](docs/PHONE-DATA.md) · [モバイルアプリ](mobile/README.md) · [iOSビルド](docs/ios-build.md) |

## コントリビュート

IssueとPull Requestを歓迎します。

- **ビルド要件：** **Rust**（`native/host`、`native/gpui`、`native/guard`、`native/voice`）、**Bun**（Webクライアント `web/` と `tools/browser`）、必要に応じて **C++ / OpenCascade**（`native/step2glb`）および **Xcode / Android SDK**（`mobile/`）。
- **はじめの一歩：** リポジトリ構成・ビルド/テスト手順・規約は [`AGENTS.md`](AGENTS.md) をご覧ください。ローカル開発ワークフローは [side-by-side開発](docs/SIDE-BY-SIDE.md)、[開発リロード](docs/DEV-RELOAD.md)、[モバイルガイド](mobile/README.md) にまとまっています。

- 実験版の KiCad 互換エディター **Backplane-eCAD** は Cargo の [Git 依存関係](https://github.com/BackplaneWorks/Backplane-eCAD)です。リポジトリにアクセスできない場合は、`native/gpui` で `../../scripts/cargo-q build --locked --no-default-features --config no-blood/config.toml` を実行してクライアントをビルドします。

## ライセンス

MIT。[LICENSE](LICENSE)をご覧ください。[KiCadフォーク](https://github.com/BackplaneWorks/Backplane_KiCad)にはKiCadのライセンスが引き続き適用されます。Backplane-eCAD のライセンスは [GPL-3.0-or-later](deploy/licenses/kicad-blood/LICENSE) です。STEPコンバーター（`native/step2glb`）はOpen CASCADE Technology（LGPL-2.1、Open CASCADEの例外付き）をリンクしています。[サードパーティーのライセンス](deploy/licenses/step2glb/NOTICE.md)をご覧ください。

<p align="center">
  <img src="docs/media/readme/cad/cats-footer-200.png" alt="Backplaneの猫たち" width="216" height="72">
</p>
