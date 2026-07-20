# Stage 與結構邊界

`stage:` 決定一條規則一次能看見多大的語音域。它不會重排規則；規則仍嚴格依 `.qy` 中的來源順序執行。

```qy
inside-stem:
    stage: stem
    p a => b a

inside-word:
    stage: word
    p a => b a

across-words:
    stage: phrase
    p => b / _ ## a
```

三個 stage 的範圍是：

| stage | 執行域 | 可以跨越 |
|---|---|---|
| `stem` | 每個顯式 stem domain | 不跨 `+` |
| `word` | 每個 prosodic word | 可跨 `+`，不跨詞間空白 |
| `phrase` | 一個 phonological phrase | 明寫 `##` 時可跨詞；不跨 `||` |

省略 `stage:` 時預設為 `word`。舊 API 建立、沒有結構 bracket 的單一 `Word` 仍視為一個 word；若沒有顯式 stem bracket，整個 word 是相容性的 implicit stem。

## 輸入中的結構標記

CLI 的每一行可以寫：

```text
tak+ta ka || mi ta
```

- `+`：stem-stage domain 分隔。
- 空白：prosodic word 分隔。
- `||`：phonological phrase 分隔。

這些符號都不會變成假音段。每個空白分隔的 word 會獨立音節化，因此音節不跨詞；同一 word 內則先移除 `+` 的結構標記再整體音節化，所以 `+` 本身不會製造音節界。

目前 `+` 是扁平輸入格式的 stage-domain 簡寫：每個 `+` component 都成為一個 `Stem` bracket；它還不是完整的 prefix/root/suffix 形態樹。

## 規則中的邊界斷言

| 記號 | 意義 |
|---|---|
| `+` | 相鄰 stem domain 的接縫 |
| `.` | 實際 syllable boundary |
| `#` | 任一 prosodic word 的左／右邊緣 |
| `##` | 兩個相鄰 prosodic words 之間的實際接縫 |
| `||` | 目前 phonological phrase 的左／右邊緣 |

`#` 與 `##` 不同：`#` 也能匹配片語最左、最右的詞緣；`##` 只匹配兩詞之間。例如：

```qy
word-final:
    stage: phrase
    N => n / _ #

before-next-k:
    stage: phrase
    N => ŋ / _ ## k
```

第一條可套用於每個 word-final `N`；第二條只在後一詞以 `k` 開頭時套用。
`stage: phrase` 只提供整個片語的可見域；普通的 `N k` 不會因此略過詞縫，
跨詞序列必須把 `##` 寫進 target 或 environment。

## Stage barrier 不是語言學邊界

執行器會阻止 matcher 越出目前 stage domain，但不會把 domain 的頭尾假裝成 `#` 或 `.`。因此 stem-final 並不自動等於 word-final，切在音節內的 `+` 也不會自動成為 syllable boundary。

```text
輸入 ap+pa
```

若整詞音節結構沒有在 `+` 處分界，`p => b / _ .` 不會只因規則是 `stage: stem` 而誤套用。

## Phrase sandhi 範例

```qy
interword-nasal-assimilation:
    stage: phrase
    N => ŋ / _ ## k
```

```text
deep:    kaN ka
surface: kaŋ ka
```

可執行的聲調遷移加跨詞同化範例見 `examples/japanese_standard_pitch_mixed.qy`。
