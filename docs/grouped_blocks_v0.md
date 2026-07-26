# `.qy` grouped block（巢狀 Then:/Else:）設計 v0

> 引擎自有語法(非 Lexurgy Kotlin;只參照 Lexurgy ANTLR `Lsc.g4` 的**行為**)。
> owner 裁定:**用大括號 `{ }` 分組**,巢狀深度 = **括號巢狀深度**(寬鬆——只比較深淺,
> **不靠縮排**);縮排純為可讀性。

## 現況缺口
`RuleBlock` IR 已遞迴(`Leaf`/`Sequential`/`FirstMatching`/`Propagate`),但 parser
(`parse_lines`)是**扁平**——`start_then`/`start_else` 只在單層 `rule.body` 疊,
巢狀/混合 Then:/Else: 目前報 `cannot mix Then: and Else: at one ungrouped block level`
(此為忠於 Lexurgy 的 `LscMixedBlock`;缺的只是 group 語法)。

## 語法:`{ }` 分組(對映 Lexurgy `( block )`,改用大括號)
```
foo:
    {
        a => b
        Then: b => c
    }
    Else: {
        d => e
        Then: e => f
    }
```
= `FirstMatching[ Sequential[a⇒b, b⇒c], Sequential[d⇒e, e⇒f] ]`。
- `{ … }` 是一個 **blockElement**(對映 `blockElement: expressionList | '{' block '}'`)。
- 巢狀靠**括號巢狀**,非縮排;縮排寬鬆(編輯器美化用)。
- **首元素也可是 group**(`{ … } Else: …`)——這正是純縮排/boundary 模型做不到、
  而括號能做的關鍵。

## `{ }` 重載處理(重要)
`.qy` 的 `{ }` 已用於**集合**(`Class vowel {a}`、`Melody tone {H, L}`、feature matrix)。
**以位置區分**:
- **block-brace** = **行級**分隔(整行只有 `{` 或 `}`,或 `Else: {` / `Then: {` 結尾)。
- **set-brace** = 語句**內聯**(`a => {i, e}`,在一條 statement 的 token 內)。
parser 逐行組裝時,「整行為 `{`/`}`」或「boundary 尾接 `{`」視為 block 分隔;其餘含
`{…}` 的 statement 行照舊當集合。兩者不會在同一位置出現,故不歧義。

## 待辦編輯器註記
**未來的 `.qy`／`.lang` 文檔編輯器應實作自動縮排(4-space)**:因為分組靠 `{ }` 而非縮排,
parser 不管縮排;但為可讀性,編輯器在 `{` 後自動 +4、`}` 前 -4,讓人眼看到層級。
（解析寬鬆、顯示嚴格。）

## 實作(parse_lines 堆疊式 builder)
1. `line_parser`:新增「整行 `{`」→ `Line::GroupOpen`、「整行 `}`」→ `Line::GroupClose`;
   `Then:`/`Else:` 可尾接 `{`(inline group open)。
2. `parse_lines`:維持 block builder **堆疊**——`{` push 新巢狀 block,`}` pop 後將其
   併為父的一個 blockElement;statement/boundary 作用於堆疊頂。同層仍不得混
   Then/Else(保留現行錯誤)。
3. codegen/round-trip 端(工作台 `.lang` 側)後續對接。

## 界線
- 本檔只定 `.qy`(引擎)側 grouped block。工作台 `.lang` 的 `PhonBlock` 已能表達巢狀,
  codegen 對接 `{ }` 形式為後續。
- Propagate 修飾與 group 的組合、group 內 Scan 等邊角另議。
