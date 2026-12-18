# vulkan-fifo-black-frame-repro

**English summary.** On an Intel Arc integrated GPU (Core Ultra 7 155H), reading the window of a Vulkan application with `PrintWindow` or `BitBlt` sometimes returns a fully black picture, and a black frame sometimes reaches the screen. This program presents only blue frames with a white box, reads its own window, and counts the black ones. It does not happen with D3D12 on the same machine, nor on a GTX 1660 SUPER or an RX 9070 XT.

```
cargo run --release -- --suite
```

It runs 10 cases of about one minute each. Do not cover the window. In the output, `reads N (... of these black M)` counts the black pictures that were read, and `DXGI: black N of M` counts the black frames seen on the screen. Run it without arguments for the other options. The code is under the MIT No Attribution license (see `LICENSE`): you may use it for anything, without credit. The rest of this file is in Japanese.

---

画面を読み取る操作（スクリーンショットなど）をすると、Vulkan のウィンドウが一瞬真っ黒になる現象を再現し、黒いコマを数えるプログラム。Windows 用。

描く絵はいつも同じで、青一色の上に白い四角を重ねる。白い四角は、ゲームが 3D の絵に重ねる文字の代わり。黒いコマも、白い四角だけが欠けたコマも、正しい結果としてはあり得ない。

## 試し方

```powershell
cargo run --release -- --suite
```

10 通りの条件を約 1 分ずつ、合わせて 11 分ほどかけて測る。そのあいだは、ウィンドウにほかのウィンドウを重ねない。結果を人に渡すときは、出た文字を最初の行から全部写す。GPU とドライバの名前、Windows の版、画面のリフレッシュレートも出る。

1 行目は、黒いコマと白い四角の無いコマを、わざと 20 コマに 1 回ずつ混ぜた確認用。どちらも 5% ほど数えられていなければ、ほかの行の数字も信用できない。

GPU が 2 つ以上あるときは `--adapter arc` のように名前の一部で選ぶ。ほかの指定は、引数を付けずに起動すると出る。

## 見分けるもの

- `--api raw`：wgpu を使わず、Vulkan を直接呼ぶ。ここで出れば、wgpu のせいではない
- `--api wgpu-vulkan` / `--api wgpu-dx12`：同じシェーダを wgpu 29.0.4 で描く
- `--poke bitblt`：画面からウィンドウの範囲を `BitBlt` で読み取る（30 ミリ秒おき）
- `--poke printwindow`：`PrintWindow` に `PW_RENDERFULLCONTENT` を付けて読み取る（30 ミリ秒おき）

`ms after a read` は、最後に読み取ってから何ミリ秒後に悪いコマが出たか。

`reads` は、画面を読み取った回数。`failed` は読み取りに失敗した回数、`box not in picture` は、読み取れたのに白い四角が写っていなかった回数、`of these black` は、そのうち真っ黒だった回数。`failed` と `box not in picture` が `reads` のほとんどを占めていたら、まともに読み取れていないので、黒いコマが 0 でも「出なかった」とは言えない。黒いコマが出る環境では、読み取った絵も黒くなることがあるので、`box not in picture` が少しだけ増えるのはおかしくない。

黒いコマは、Desktop Duplication で受け取った画面を調べて数える。画面の中身は保存せず、数だけを残す。`--watch gdi` は GDI で数えるが、それ自体が画面を読み取るので、現象を起こしてしまう。

自分の目で確かめるときは、何も読み取らない `--watch off` を使う。Desktop Duplication を使うと画面の出し方が変わり、元からある点滅が隠れることもあり得るからだ。

## 分かっていること

Intel の内蔵 GPU では、新しいドライバでも再現した。NVIDIA と AMD の GPU では再現しなかった。

### Intel Arc Graphics、ドライバ 32.0.101.8861（再現した）

Intel Core Ultra 7 155H の内蔵 GPU（Intel Arc Graphics）、ドライバ 32.0.101.8861、Windows 11（ビルド 26300）、60 Hz、垂直同期あり（Fifo）、1 フレームの GPU 時間は約 14 ms。2026-12-17 に測った。

| 描き方 | 読み取り（30 ミリ秒おき） | 調べたコマ | 黒いコマ | 白い四角だけ欠けたコマ |
|---|---|---|---|---|
| Vulkan（直接と wgpu の合計） | なし | 6,982 | 0 | 0 |
| Vulkan（直接と wgpu の合計） | あり | 19,378 | 205 | 0 |
| DX12（wgpu） | なし | 3,164 | 0 | 0 |
| DX12（wgpu） | あり | 8,259 | 0 | 0 |

- 黒いコマは、読み取った直後に出る。時間を表示した 126 コマでは、ほとんどが 12 ミリ秒以内で、長くても 22 ミリ秒だった（表示は 1 条件につき 40 コマまで）
- 2 秒おきに読み取ったときは、13,809 コマのうち 1 コマだけだった
- 黒いコマは、Vulkan を直接呼ぶ版でも出た
- 表示する前に GPU の完了を待っても（`--wait-gpu`）出た（6,877 コマのうち 12 コマ。白い四角を足す前の版で測った）
- 黒いコマの割合は、測るたびに変わる。読み取りの成否を数えるようにした版で 1 条件 20 秒ずつ測り直すと、読み取りありの Vulkan で 4,575 コマのうち 19 コマだった。読み取りに失敗した回数は 0 で、読み取った絵にも、黒いコマとほぼ同じ数だけ白い四角が写っていなかった
- Vulkan を直接呼ぶ版は、検証レイヤー（同期の確かめを含む）で指摘が出なかった

### Intel Arc Graphics、ドライバ 32.0.101.9261（再現した）

同じ PC のドライバを、2026-12-18 の時点で最新の正式版に更新して測った。Windows も、ビルド 26300.9974 から 26300.10248 に上がっていた。読み取りありの条件を 3 回ずつ（DX12 の `BitBlt` だけ 2 回）測った合計は次のとおり。

| 描き方 | 調べたコマ | 画面に出た黒いコマ | 読み取った回数 | 白い四角が写っていなかった絵 |
|---|---|---|---|---|
| Vulkan（直接と wgpu の合計） | 40,491 | 7 | 10,935 | 994 |
| DX12（wgpu） | 15,547 | 0 | 3,976 | 0 |

- 画面に出る黒いコマは前のドライバより減ったが、読み取った絵が黒くなる割合は増えた。ドライバと Windows が同時に変わったので、どちらのせいかは分からない
- 2 回目と 3 回目の測定では、白い四角が写っていなかった絵の色も調べた。783 枚すべてが真っ黒だった
- 割合は条件と回によって大きく変わる。3 回目の測定では、画面に出た黒いコマは 0 だった
- 読み取りなしの Vulkan では、13,310 コマのうち黒いコマは 0 だった

### NVIDIA GeForce GTX 1660 SUPER（再現しなかった）

ドライバ 610.88、Windows 11（ビルド 26300）、60 Hz、垂直同期あり（Fifo）、1 フレームの GPU 時間は約 14 ms。2026-12-17 に `--suite` で測った。

| 描き方 | 読み取り（30 ミリ秒おき） | 調べたコマ | 黒いコマ | 白い四角だけ欠けたコマ |
|---|---|---|---|---|
| Vulkan（直接と wgpu の合計） | なし | 7,202 | 0 | 0 |
| Vulkan（直接と wgpu の合計） | あり | 14,404 | 0 | 0 |
| DX12（wgpu） | なし | 3,601 | 0 | 0 |
| DX12（wgpu） | あり | 7,202 | 0 | 0 |

- 確認用の条件では、3,211 コマのうち、黒いコマと白い四角の無いコマを 161 ずつ（どちらも 5.0%）数えた
- Intel と同じ割合（約 1.1%）で出るなら、Vulkan で読み取りありのときに 150 コマほど黒くなるはずだった
- `BitBlt` と `PrintWindow` が成功したかどうかは、測ったときの版では確かめていないので分からない。今の版は `reads` に出すので、測り直せば分かる

### AMD Radeon RX 9070 XT（再現しなかった）

ドライバ 26.11.2、Windows 11（ビルド 26300.9974）、240 Hz、垂直同期あり（Fifo）、1 フレームの GPU 時間は約 14 ms。協力してくれた人に `--suite` で測ってもらった。

| 描き方 | 調べたコマ | 画面に出た黒いコマ | 読み取った回数 | 白い四角が写っていなかった絵 |
|---|---|---|---|---|
| Vulkan（直接と wgpu の合計）、読み取りあり | 9,256 | 0 | 3,112 | 0 |
| DX12（wgpu）、読み取りあり | 4,434 | 0 | 1,584 | 0 |

- 読み取りは一度も失敗しなかった
- 画面が 240 Hz なので、60 Hz で測ったほかの 2 台とは、画像が画面に出るタイミングの条件が違う

### まだ分からないこと

同じ Windows のビルドでも NVIDIA と AMD では出なかったので、Intel の GPU かドライバが関わっている可能性が高い。ただし、Intel のドライバの問題だとは言い切れない。GPU によって Windows の画面の出し方が変わり、その違いが効いていることもあり得る。Intel の GPU も 1 台でしか測っていない。

## ライセンス

MIT No Attribution（MIT-0）。誰でも、どんな目的にも、作者の表示なしで使ってよい。文面は `LICENSE` にある。
