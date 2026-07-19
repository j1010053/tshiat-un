# 4. Lexurgy 匯入

使用 CLI 將 `.lsc` 轉為 `.qy`：

```text
tshiatun convert lexurgy input.lsc -o output.qy
tshiatun convert lexurgy --strict input.lsc > output.qy
```

轉換後的 qy 會再被編譯一次；因此 CLI 不會把不能載入的檔案當成成功輸出。
預設模式會把未支援 statement 保留為註解並給 warning；`--strict` 則直接失敗，
適合 CI。

## 已對應的核心記號

| Lexurgy | qy |
| --- | --- |
| `$`（詞界） | `#` |
| `$Place`（feature variable） | `αPlace` |
| `[!vel]` | `[!vel]` |
| `/` 正環境 | `/` 正環境 |
| `//` 排除環境 | `//` 排除環境 |

線性／音段子集支援 `Feature`、`Symbol`、平面 `Class`、特徵矩陣、量詞、
有序 alternatives、filter、propagate、簡單附加符號，以及不會增加音段數的
literal replacement。

## 有意暫緩的功能

下列項目不會被靜默近似：Deromanizer／Romanizer、stress、syllable feature、
autosegment `Element`、capture、跨詞 `$$`、Then／Else、group、數值量詞範圍、
方向控制與進階附加符號。遇到它們時，先檢查 warning 或以 `--strict` 固定拒絕。

匯入後應用 `--trace` 比對每條規則，而不只比對最後字串；這能最快找出 lexical
inventory、韻律解析或尚未支援語法造成的差異。
