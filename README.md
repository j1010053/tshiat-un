# TshiatŪn(切韻)

**Autosegmental sound-change engine** — 自體段音變演化引擎。
多層音韻表徵(聲調、鼻化、和諧為一等公民)、歷時音變規則 DSL、莫拉級韻律結構。
規則檔副檔名:**`.qy`**。

## 快速開始

```
cargo run -p tshiatun-cli --bin tshiatun -- examples/8_1_tonogenesis.qy examples/words.txt
# pa[H]  pa[L]  …(詞表′,一行一詞)
tshiatun --trace <rules.qy> <words.txt>   # 逐規則推導表 + spell-out
tshiatun convert lexurgy rules.lsc -o rules.qy
```

## 特色

- **自體段本體**:浮游調(含原位記憶)、延展、輪廓、穩定性(錨點刪→調浮游)——
  線性模型會丟失的聲調行為,這裡是原生語意。
- **韻律結構 = Span 層**:空莫拉是可修復的暫態(補償性延長)、weight-by-position、
  lazy reparse、可自定韻律域。
- **凍結快照語意**:每個 simultaneous leaf 一次 commit；parallel expression
  不自我餵食，`Then:` 才建立後續 commit；iterative(spread/shift)顯式方向。
- **Scan**:全域位置定址的唯一入口(序數、序列相鄰、第一個 Ø)。
- **Spell-out 純函數**:contour 查表、衝突檢查、長元音 ː。
- **Lexurgy 匯入**:`.lsc → .qy` 的 segmental 子集，支援獨立 `α/β/γFeature`
  （含 `\a\`／`\b\`／`\g\` ASCII aliases）、`#`、
  序列量詞、有序 alternatives、排除環境、filter、propagate、`Then:`／`Else:`
  block 與簡單附加符號；
  stress／syllable／autosegment 與轉寫會以可定位診斷暫緩。
- 詳細語法速查:`crates/cli/README.md`;完整規格見主專案設計文件。
- 入門教學:[`tutorial/`](tutorial/README.md)（最小規則、特徵／環境、旋律層與 Lexurgy 匯入）。

## 驗證

- 音變教科書六案(tonogenesis / 鼻化和諧 / 聲調穩定 / 補償性延長 / ATR 和諧 / Bantu Scan)
  端到端 insta 快照(`examples/`)。
- Lexurgy 社群測試集黃金子集 **8/8** 一致(`crates/dsl/tests/lexurgy_golden.rs`;
  語料經 git submodule 取得:`git submodule update --init`)。

## 授權

GPL-3.0-or-later(見 `LICENSE`)。corpus/lexurgy 為上游 GPL-3.0 測試語料 submodule,不 vendor。
