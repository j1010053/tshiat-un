# qy 語法教學

這份教學以目前可執行的 qy 子集為準。規則檔副檔名為 `.qy`；CLI 讀取
一個規則檔與一個「每行一個 deep form」的詞表，並輸出 spell-out 後的
surface form。

```text
tshiatun rules.qy words.txt
tshiatun --trace rules.qy words.txt
```

建議依下列順序閱讀：

1. [01-最小規則.md](01-最小規則.md)：宣告音段、類別與第一條置換規則。
2. [02-環境與特徵.md](02-環境與特徵.md)：環境、`#` 詞界、否定與 `α` 特徵變數。
3. [03-旋律層與聲調.md](03-旋律層與聲調.md)：floating melody、停靠與 spell-out。
4. [04-Lexurgy-匯入.md](04-Lexurgy-匯入.md)：`.lsc → .qy` 與目前刻意暫緩的項目。
5. [05-stage與結構邊界.md](05-stage與結構邊界.md)：`stem`／`word`／`phrase` 執行域，以及 `+`、`.`、`#`、`##`、`||`。

可直接執行的延伸範例位於 `examples/`：`8_1_tonogenesis.qy` 展示聲調，
`8_4_compensatory.qy` 展示 `Parse`，
`japanese_standard_pitch_corpus.qy` 則把底層 lexical accent 遷移到 tone tier。

## 先記住的三件事

- `Symbol` 是詞表可輸入的音段。造詞器依已宣告 symbol 作最長匹配，所以
  宣告 `ts` 後，輸入 `tsa` 會先匹配 `ts`，再匹配 `a`。
- 一個具名規則以 `名稱:` 開始；其下縮排的每一行是該規則的操作。規則在凍結
  快照上匹配、一次提交，不能在同一規則內反覆餵回自己。
- `Spell-out` 決定最終顯示。若有 `Melody tone`，通常必須給出 `empty tone`
  的預設值，否則未關聯的莫拉沒有可顯示的 tone。
