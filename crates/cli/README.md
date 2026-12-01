# conlang — 獨立音變演化引擎(CLI)

Autosegmental(自體段)音變 DSL:多層音韻表徵(聲調/鼻化/和諧為一等公民)、
歷時音變規則、莫拉級韻律結構。可獨立使用,不依賴工作台其餘部分(P20)。

## 用法

```
tshiatun <rules.qy> <words.txt>            # 深層形式 → 表層形式（一行可含多詞 phrase）
tshiatun --trace <rules.qy> <words.txt>    # 逐 named rule 推導表 + spell-out
tshiatun convert lexurgy input.lsc -o output.qy
tshiatun convert lexurgy --strict input.lsc > output.qy
```

詞表輸入以 `+` 分 stem-stage domain、一般空白分 prosodic word、`||` 分
phonological phrase。規則端的 `#` 是每個詞的邊緣，`##` 是兩詞之間的接縫，
`.` 是實際音節界，`||` 是片語外緣。`stage: stem|word|phrase` 只限制規則的
可見域，不會把 stage scope 的頭尾偽裝成這些語言學邊界。

## Lexurgy `.lsc` 相容層

轉換器保留來源行列與 UTF-8 span，將 Lexurgy 詞界 `$` 轉為 qy `#`、矩陣內
`$Place` 轉為 `αPlace`。預設會把暫緩的完整 statement／rule block 保存成 qy
註解並輸出 warning；`--strict` 則直接拒絕。CLI 寫檔前會再編譯產生的 qy，
避免回報一份實際不能載入的檔案。

目前可執行的線性／音段子集：

- `Feature`（含 `*default`）、`Symbol`、平面 `Class` 與未宣告 opaque literal。
- 多音段 input/output literal（依宣告 symbol 貪婪切分，支援合併）、`*` 刪除、
  `?`／`*`／`+` 量詞與有序回溯。
- `{A, B} => {C, D}` 位置配對、同 expression 重疊優先序。
- 矩陣否定 `!value`、獨立特徵變數 `α/β/γFeature`（ASCII 可寫
  `\a\Feature`／`\b\Feature`／`\g\Feature`）、`/` 正環境與 `//` 排除環境。
- 規則 filter 的 filtered projection、`propagate` 固定點與循環／上限偵測。
- Lexurgy block：同 leaf simultaneous、`Then:` 依序 commit、`Else:` 第一命中；
  `word` stage 會讓每個 prosodic word 各自選擇 `Else:` 分支。`.qy` 可用行級
  `{ }` 建立巢狀 grouped block，`Then:`／`Else:` 可尾接 `{`，並可與
  `propagate` 組合。
- 簡單非 floating、非重音的附加符號；轉換器會產生對應 Symbol variants。
- capture：Lexurgy `@cons$1`／`( … )$1`／`$1`／`~$1` 轉為 qy `@cons%1`／
  `( … )%1`／`%1`／`%1`（語法見 tutorial 02）。

目前明確暫緩：

- Deromanizer／Romanizer。
- Syllables、syllable feature、stress 與 autosegment `Element`。
- 連音節結構一起複製的 capture（`$.1`）、以 `$$` 作結構替換／接詞；環境中的
  同一實體行、沒有 repeater 的裸 `$$` 已可轉為 qy `##`，轉換器並會為該
  rule block 加上 `stage: phrase`。
- capture 以外的 Lexurgy 括號 group 自動轉換（`.qy` 引擎本身已支援 `{ }` grouped block）、
  數值量詞範圍、`ltr`／`rtl` 與 floating／`first` 等進階附加符號。
- 會增加音段數的 literal replacement（例如 `a => bc`）；CLI 目前會拒絕，
  不會以單一 opaque symbol 近似。

上述暫緩項目不會被靜默近似成另一種 qy 語意。

## 規則檔速查

```text
/* 註解(可跨行) */
Feature voice(+voice, -voice)          /* 特徵宣告(Lexurgy 對齊形) */
Symbol b [+voice]                      /* 符號 = 具名特徵束 */
Class vowel {a, e, i}
Parse mora: @vowel | @vowel :: @cons   /* weight-by-position 莫拉 */
Parse syllable: @cons? :: @vowel :: @cons?
Prosody mora < syllable < foot < pword /* 可自定韻律域(I14) */
Melody tone {H, M, L} anchor mora      /* 旋律層(自體段) */

rule-name:                             /* 具名規則;stage: stem|word|phrase 可標 */
    [+voice]&onset => [-voice]         /* 音段規則:A => B / C _ D;* = 刪除 */
    insert H floating near mora / onset&[-voice] _
    Then: [-voice] => [+voice]         /* 讀取前一 leaf commit 後的 Word */
choice: a => i / b _ d
    Else: u => o / b _ g               /* 前支有 match（即使同值）就短路 */
dock-t: dock tone&floating strategy nearest
spr:    spread +nasal rightward blocked-by [-sonorant] within pword
fill-t: fill tone Ø => M within pword
lower-t: replace <tone>H => L / <tone>L _ <tone>L
release-t: delink <tone>H / onset&[+voice] _
lose-t: delete <tone>L // _ #
clear-floats: delete tone&floating
ocp:    merge adjacent-equal

Scan tone along syllable within pword from right:
    associate H -> <syl>[2]            /* 位置定址只在 Scan(D3) */

Spell-out:
    order tone
    empty tone => M
    contour tone:{H L} => falling
```

完整語法:`docs/specifications/02_語法規格_v0.3.md`;範例:`examples/8_1`–`8_6`(音變教科書六案)。

## 語意要點

- 每個 simultaneous leaf 一次 commit；`Then:` 才開下一 leaf，`Else:` 依 match
  選第一支。trace 仍維持每條 named rule 一筆。
- 浮游自體段合法且有原位記憶;錨點被刪 → 調浮游(stability)。
- `delete` 刪除自體段，`replace` 改為同 tier 的值，`delink` 解除聯結。三者逐錨點
  比對環境。若 H 同時掛在兩個莫拉，只有第二個命中 `replace H => L`，結果是前一個
  莫拉保留 H，後一個帶 L。解除最後一條聯結會留下浮游 H，之後可用 `dock` 掛回。
  同一拍解除多條聯結時，浮游原位取最左側被 `delink` 選中的錨點。
- `<tone>H` 指定 tier 和值，`tone` 選整層，未限定的值須只在一個 tier 宣告。
  預設選已聯結者，加 `&floating` 則只選浮游者。浮游調的音段環境使用其原位，
  缺少原位時無法命中音段條件。`delink` 需要實際聯結，遇到浮游調時可繼續嘗試 `Else:`。
- `/` 是正環境，`//` 是排除環境，`{p _, b _}` 表示擇一。音段環境在錨點涵蓋的
  完整音段區間兩側比對。`<tone>H _ <tone>H` 讀取同 tier 上相鄰可見的兩個自體段，
  `_~H` 檢查當前錨點的直接聯結，`_~<register>D` 可指定另一層。同側可寫音段序列
  或同 tier 的值序列；兩側可以各用不同序列。同 tier 的值序列目前只支援固定長度。
  跨詞比對須用 `stage: phrase` 並明寫 `##`。
- 同一 leaf 的三種編輯共同讀取輸入快照，重疊的聯結由先寫的編輯取得。
  `Then:` 才能依剛改出的值或浮游狀態再套用規則。
- 空莫拉是可修復的暫態(補償性延長);spell-out 是純函數,雙莫拉 → `ː`。
- lazy reparse:音段變動只標記過期,下一條讀韻律結構的規則比對前才依 `Parse`
  重剖;`dominate`/`release` 看舊結構;`reparse syllable` 可顯式重剖(tutorial 03)。

## 驗證

Lexurgy 社群測試集黃金子集 8/8 通過(`crates/dsl/tests/lexurgy_golden.rs`);
範例 8.1–8.6 端到端 insta 快照。授權:暫未定案(I7)。
