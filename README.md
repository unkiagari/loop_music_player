# Loop Music Player

Windows x64・macOS（Apple シリコン）向けの常駐用ループプレーヤー。Rust、Slint（winit + software）、rodio を使用します。

右端のボタンを左クリックするとコンパクト、プレイリスト、設定の順に循環します。アイコンは次の画面を示します。プレイリストでは部分一致検索とスクロールができます。選曲後も一覧を保持し、指定時間後はフォルダー全体から次の曲を選びます。

1. 設定の Folder で MP3、WAV または OGG Vorbis があるフォルダを選びます。サブフォルダは検索しません。表示はフォルダー名のみで、設定にはフルパスを保存します。右端の再読み込みボタンで追加・削除を反映できます。再生中の曲とその周の再生履歴は維持されます。
2. Play でシャッフル再生します。1曲を繰り返し、指定時間ごとに次の曲へ移ります。全曲を一巡すると再抽選します。1曲だけならそのままループします。
3. Next で手動切替、Stop で停止します。フォルダ変更時は停止します。

切替間隔は1〜1440分（初期10分）、フェードは0〜5秒（0.1秒刻み、初期3秒、0秒で即時切替）、音量は0〜100%（初期50%）。フェードの変更は次の曲から反映されます。設定は Windows では `%LOCALAPPDATA%\LoopMusicPlayer\settings.json`、Mac では `~/Library/Application Support/LoopMusicPlayer/settings.json` に保存されます。旧版の localStorage からの移行はありません。

MP3・WAV は rodio で、OGG Vorbis は lewton と上限付き先読みキューでストリーミング再生します。切替中のみ2つの Sink を使用します。圧縮形式や出力環境によってループ境界に無音が入ることがあります。

設定の Always on top は初期値オフです。オンにすると、どのパネルでも通常ウィンドウより手前に表示されます。変更はすぐに反映され、次回起動時にも復元されます。

設定の Style で見た目を Mint（初期値）、Light、Amp、Ivy、Momo、Agari から選べます。再生を止めずに切り替わり、次回起動時にも復元されます。

## ビルドと検証

### macOS（Apple シリコン）

Xcode Command Line Tools と arm64 版 Rust stable（1.101 以降）を用意し、リポジトリ直下で実行します。

    cargo test --release --locked
    bash scripts/package-macos.sh

`target/release/` に `LoopMusicPlayer.app` と `LoopMusicPlayer_2.1.0_macos_arm64.zip` ができます。外付けディスクでビルドできない場合は、実行前に `export CARGO_TARGET_DIR="$HOME/Library/Caches/LoopMusicPlayer/target"` で出力先を変更できます。アプリは ad-hoc 署名のみで未公証です。

初回は ZIP を展開して `LoopMusicPlayer.app` を開きます。未公証の警告で起動できない場合は、入手元を確認してから「システム設定」→「プライバシーとセキュリティ」で「このまま開く」を選んでください。

### Windows

Windows の Rust stable（1.101 以降）と対応するリンカーを用意します。検証環境は x86_64-pc-windows-gnu です。

    cargo build --release --locked
    cargo test --release --locked
    .\target\release\loop_music_player.exe

リリース版の EXE には、Cargo.toml の trim-paths により、ビルドした PC のフォルダーの場所が入りません。公開前に次を PowerShell で実行し、パスに含まれるユーザー名の数が 0 になることを確かめます。

    [regex]::Matches(([Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$PWD\target\release\loop_music_player.exe")) -replace '\0'), '[\\/]' + [regex]::Escape($env:USERNAME), 'IgnoreCase').Count

音声出力の検証は target/tones に short.mp3 と long.mp3 を置き、次を実行します。音が出ます。

    cargo test --release playback_smoke -- --ignored --nocapture

このテストは再生位置の進行、切替期限の判定、フェード後の旧 Sink の解放を確認します。切替期限は経過時間を加算して検証します。

## 無音の切り分け

MP3 は rodio 0.20 の minimp3 バックエンドでストリーミング再生します。ビルドには対応する C コンパイラーも必要です。

書き込み可能なフォルダーで EXE に --diagnose を付けて起動すると、同じ場所の playback.log に再生中のみ約1秒ごとに記録します。通常起動では記録しません。音源、曲名、パスは記録しません。ログは約512 KiBを超えるとリセットします。

    .\loop_music_player.exe --diagnose

- pos_ms は現在の Sink が処理した時間です。ループしても増え続け、曲を切り替えると再びゼロから始まります。
- peak は現在の曲の音量調整前の絶対値ピーク（0〜32768）です。advanced=true でも peak=0 が続く場合、デコード結果が無音です。
- gain と old_gain は現在の曲と切替前の曲の音量倍率です。音声デバイス側のミュート、実際のスピーカー出力はこのログでは判定できません。
- advanced=false が連続した場合は再生位置が動いていません。empty=true は再生キューが空です。

ローカル音源でデコーダーを検証するには、1秒以上で有音部分のあるファイルを環境変数 LOOP_TEST_FILE に指定してください。次のテストは発音やファイルの変更を行わず、単発デコードとループ2周の全サンプルを比較します。

    cargo test --release --locked decode_two_passes -- --ignored --nocapture


## OGG Vorbis の区間ループ

単一ストリームの .ogg に対応します。Vorbis Comment の LOOPSTART はチャンネルごとの0起点のサンプル位置、LOOPLENGTH は長さです。開始位置と長さの和を終端（含まない）とします。初回は先頭から終端直前まで、以降は指定区間だけを再生します。開始位置の省略時は0、長さがない場合は曲末を使います。タグなし、数値不正、範囲外、同じタグの値が矛盾する場合は曲全体をループします。LOOPTAIL=1 の場合、終端と同時に次周の本編を開始し、前周の終端以降をファイル末尾まで等倍で加算します。0・省略時は通常ループです。残響は本編と同じ音量・停止・曲間フェードに従います。16ビットの範囲を超える合計値は制限します。極端に長い残響では同時に保持する残響デコーダーを16個までとし、超過時は古いものから解放します。

LOOP_TEST_DIR に .ogg を含むフォルダーを指定して、初回と以後2周の全サンプルを逐次デコード結果と比較できます。

    cargo test --release --locked compare_loops -- --ignored --nocapture
