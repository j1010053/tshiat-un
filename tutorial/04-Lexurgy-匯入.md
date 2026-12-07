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
| `*`（空元素：刪除／插入） | `*` |
| `$$`（環境中的跨詞接縫） | `##` |
| `$Place`（feature variable） | `αPlace` |
| `@cons$1`、`( … )$1`（capture 定義） | `@cons%1`、`( … )%1` |
| `$1`、`~$1`（capture 引用） | `%1`（`~` 在 qy 表示聯結；Lexurgy 的浮動附加符號在 qy 屬 melody tier，`%1` 本來就只帶音段） |
| `Then:` | `Then:`（前一 leaf commit 後再執行） |
| `Else:` | `Else:`（採第一個有 match 的分支） |
| `[!vel]` | `[!vel]` |
| `/` 正環境 | `/` 正環境 |
| `//` 排除環境 | `//` 排除環境 |

含有同一實體行、無 repeater 的裸環境 `$$` 之 rule block，會自動加入
`stage: phrase`。普通音段相鄰仍不能越過詞縫；只有規則明寫的 `##` 會授權
該次跨詞匹配。`$$?`／`$$*`／`$$+` 與跨行 environment 目前會明確 defer。

線性／音段子集支援 `Feature`、`Symbol`、平面 `Class`、特徵矩陣、量詞、
有序 alternatives、filter、propagate、`Then:`／`Else:` block、簡單附加符號、
literal replacement（含 `a => bc` 這類 1→N 擴張），以及空元素的刪除與插入
（`h => *`、`* => e / $ _ s`）。同一平坦 block 只能使用一種
separator；混合 `Then:` 與 `Else:` 必須等待括號 group 支援。`Else:` 判斷的是
match，不是輸出是否改變，所以 `a => a` 也會阻止後續 `Else:`。

## 有意暫緩的功能

下列項目不會被靜默近似：Deromanizer／Romanizer、stress、syllable feature、
autosegment `Element`、連音節結構一起複製的 capture（`$.1`）、以 `$$` 作結構
替換／接詞、capture 以外的括號 group（含巢狀）、數值量詞範圍、方向控制與進階
附加符號。遇到它們時，先檢查 warning 或以 `--strict`
固定拒絕。

匯入後應用 `--trace` 比對每條規則，而不只比對最後字串；這能最快找出 lexical
inventory、韻律解析或尚未支援語法造成的差異。
