# tshiat-un 音變引擎:協作者框架限制與開發要求(v1.1)

> **tshiat-un 是一個獨立的音變引擎**(sound change engine)——輸入一份音變規則檔與一份詞表,輸出演化後的詞表。可作為命令列工具與函式庫獨立發布,對標 Lexurgy。
> 本文件是 tshiat-un 協作者的**完整工作範圍**。你不需要知道它未來會被嵌入什麼更大的系統——那與本引擎無關。你只面對:**詞的表徵、音變規則語言、規則的執行、對外 API**。
>
> v1.1 決策:表面規則語意以 Lexurgy 原生的 simultaneous/`Then:`/`Else:` 為相容基準;syllable 與 stress 不建立第二套語法或執行模型,一律 lowering 到 prosody/melody tiers。

---

## 0. 這個引擎在做什麼

```
規則檔(.lsc/.rule)  ┐
                     ├─▶  tshiat-un  ─▶  演化後的詞表
詞表(字串清單)     ┘
```

一台「音變機器」:給它歷史音變規則 + 一批詞,它把每個詞依規則演化,吐回結果。核心價值是**表徵夠力**(能處理聲調、和諧、韻律、非串接構詞等非線性現象)且**可獨立驗證**。

---

## 1. 核心表徵:Word 是什麼(改任何表徵碼前必讀)

Word 不是一串字母,是一個**自體段(autosegmental)結構**——多條並行的 tier,tier 之間用聯結(association)連起來。這是本引擎能處理聲調/和諧/長度交替的根本原因。

```
骨架(skeleton)      C V C V ...        ← 時間位置
韻律(prosody)       μ σ Ft ω φ ι U     ← 七層韻律階層(mora→utterance)
旋律(melody tiers)  聲調 / 鼻化 / ATR … ← 各自獨立的特徵序列
形態括號(brackets)  [ ... ]            ← 標記成分邊界
```

**表徵限制(硬規則)**:

1. **Word 是「臨時的處理單位」,不是儲存單位**。它由呼叫端建構、跑完規則、拿回結果;引擎不擁有詞庫。預設是一個韻律詞(ω),連音規則可擴大到片語/語段(φ/ι/U)。
2. **相鄰性是 tier 相對的**。同一 tier 上相鄰的兩個元素,在字串上可能隔很遠(兩個相鄰聲調中間可隔數個音節)。**任何「相鄰」判斷必須指明在哪個 tier**。字串只是預設 tier。
3. **Syllable 與 stress 共用通用表徵**:syllable 是 prosody 的 Span/節點;stress 是錨定到 syllable 或 mora 的 melody tier。不得另建 syllable/stress 專用 AST、Word 欄位、matcher 或執行器。Lexurgy 的 `Syllables:`、syllable feature、stress/diacritic 僅是匯入語法,解析後立即 lowering 到 `Prosody`/`Parse`/`Melody`。
4. **表徵改動走 snapshot-and-actions**:simultaneous leaf 不直接改 Word,而是在凍結的快照上計算出一串 Action,再一次 commit。`Then:`/`propagate` 可讓同一 named rule 依序執行多個 leaf；快照 = clone(不用 persistent 結構)。
5. **不用通用圖結構**:韻律是 Span 序列、聯結是 tier 上的索引對;**不引 petgraph/slotmap**。錨點(AnchorRef)= 層級 + 索引,commit 時重編。
6. **空節點/浮游元素是合法的暫態**,不是錯誤——不得因此 panic。

## 2. 音變規則語言(能寫什麼)

規則語言分兩類語句:

**宣告(定義音系原子)**
```
Feature voice                       # 二元特徵以 +/- 表示
Feature Nasal(*unnas, nas)
Feature Place(lab, apic, vel)
Symbol  m [+voice nas lab]
Class   vowel {a, e, i, o, u}       # 音段集合

# 特徵變數:α/β/γ 是彼此獨立的 binding identity
[αPlace] [βPlace] => [αPlace] [βPlace]
# 純 ASCII 別名:\a\ = α、\b\ = β、\g\ = γ
[\a\Place] [\b\Place] => [\a\Place] [\b\Place]
```

**規則(狀態轉換,`=>`)**
```
a => ə / _#                         # a 在詞尾變 ə
[+voice] => [-voice] / _#           # 詞尾清化

vowel-choice:                       # 同一 block:同時找套用點,前式優先
    a => i / b _ d
    a => u

sequential:
    a => i
    Then: i => e                    # 後式讀取前式 commit 後的結果

hierarchical-fallback:
    a => i / b _ d
    Else: u => o / b _ g            # 前層未 match/未回傳結果才嘗試此層
```

規則語言的**限制**:

1. **必須區分 named rule 與 expression**:不同 named rules 依來源順序執行;同一 named rule、同一 simultaneous group 內的 expressions 共享凍結快照,不能把兩者都籠統稱為「獨立規則」。宣告無執行順序。
2. **同層衝突採 Lexurgy precedence**:同一 simultaneous group 先同時找出候選;作用範圍衝突時,較早書寫的 expression 勝出。逐位置的 Elsewhere 效果用同層順序(必要時加 `//` 排除環境)表達,不另設 inline `else`。
3. **`Then:` 是序列邊界**:先完成前一 block 的 match/actions/commit/validation,下一 block 才讀取新 Word。它不是條件分支關鍵詞。
4. **`Else:` 是 first-matching fallback**:各 branch 從同一層輸入依來源順序嘗試,第一個 **match 並回傳非 null 結果**的 branch 勝出,後續 branch 不再執行。是否命中不得用 commit 前後的 Word 相等判定;identity rewrite(如 `a => a`)雖不改變輸出,仍算命中並阻擋後續 `Else:`。它不是逐位置 fallback。
5. **同一平坦層只能有一種 block separator**:未加括號時,同一 named rule 可全為 `Then:` 鏈或全為 `Else:` 鏈,不得混用;需要 `Then:`/`Else:` 交錯時必須用括號建立巢狀 block。括號 group 屬後續階段,Stage 1 應對平坦混用給出可定位錯誤,不可自行猜測結合順序。
6. **特徵變數具有獨立 identity**:`[αPlace]`、`[βPlace]`、`[γPlace]` 中的 α/β/γ 是傳統語音學變數,可在 pattern 綁定並在同一 match/emission 中引用;不同字母不得因 Feature 名稱相同而共用 binding。ASCII 替代記法為反斜線包圍的變數名:`\a\`、`\b\`、`\g\` 分別 canonicalize 為 α、β、γ;語法一般化保留 `\<ASCII letter>\` 作為獨立變數 identity,不得把反斜線內容當 Feature 名稱的一部分。
7. **環境可引用 tier**:`<tone>H _ <tone>H`(聲調相鄰)、`_~H`(聯結到 H);記法 `~`(聯結)、`<tier>`、`[n]`(序數)是既有的,不要另造。
8. **Scan(掃描)是唯一的受控非正則點**:序列相鄰、序數尾槽等由 Scan 處理。Lexurgy `ltr`/`rtl`/`propagate`/filter 等表面修飾詞 lowering 到受控 Scan/runner 策略;Scan 是永久直譯器,**不擴成通用查詢語言**。未來若加入 FST,不合資格的規則必須保守回退 reference executor。
9. **Spell-out(拼讀)是純函數**:表徵 → 表層字串。禁止在 spell-out 內做 rewrite/search/spread —— 違反是嚴重錯誤。Lexurgy Deromanizer/Romanizer 若支援,是管線邊界的規則 block,不得偷偷塞進 spell-out。
10. **Syllable/stress 沒有平行 DSL**:`.qy` 使用通用 `Prosody`/`Parse`/`Melody`;`.lsc` 匯入器可接受 Lexurgy 原生寫法,但 lowering 後規則一律查詢 prosody 節點與 melody association。`[str]` 不得當作普通音段 feature。

## 3. 執行語意(規則怎麼跑)

Stage 1 的 Block IR 只有三種語意節點:

- `Simultaneous(expressions)`:所有 expression 讀取同一凍結快照,先同時產生候選 actions,再依來源順序解決重疊衝突並一次 commit。
- `Sequential(blocks)`:對應 `Then:`;每個子 block 完成 match/actions/commit/validation 後,下一個子 block 才讀取其輸出。
- `FirstMatching(blocks)`:對應 `Else:`;各子 block 從該節點的同一輸入依序嘗試,第一個回傳 matched/non-null 的子 block即短路勝出。回傳值可以與輸入結構相等。

`propagate` 是包住上述任一 block 的正交執行修飾詞,不是第四種選擇／排序語意；`Then propagate:` 只重跑其後的子 block,具名規則頭的 `propagate` 則重跑整棵 block。

Stage 1 只解析平坦、同類 separator 鏈;巢狀 Block IR 雖保留遞迴形狀,但括號 group 的表面語法與 lowering 屬後續 `[L-MISS]` 階段。在 `word` stage,`FirstMatching` 必須對每個 pword 分別選 branch:同一 phrase Word 中,第一個 pword 命中 branch 1 不得阻止另一個 pword 嘗試 branch 2。`phrase` stage 才以所選 phrase domain 作為一次 block 評估單位。

`word`/`stem` domain 的執行身分綁定 `Word::morph` 的穩定 bracket slot,不以每次 commit 後重算的非空 ordinal 代表;因此前一個 `Then:` leaf 即使刪空整個 domain,後一 leaf 仍可執行 melody-only 動作,且不會漂移到右鄰 domain。單一 simultaneous leaf 會將所有 active domains 的 tagged action fragments 在同一 snapshot 上規劃,合併 shared-melody delete/delink 後只 commit 一次；`Insert` 不得去重,並依 tier/凍結插入槽/全域錨點座標正規化順序。segment deletion 使 autosegment 浮游時須保留原 word/stem bracket provenance,不可只靠重排後的數值 `origin` 判斷所屬 domain。

單一 simultaneous leaf 的生命週期(唯一實作處):
```
Parallel Match → Action Evaluation → Commit → Validation → Lazy Reparse Mark
```

**執行限制**:

1. **一次呼叫跑「一個 stage、一趟」**。stage(`stem`/`word`/`phrase`)對本引擎只是**惰性標籤**——你依標籤過濾 named rules,但「哪個 stage 先跑、要不要重跑整個 stage」由呼叫端決定。這裡的「一趟」不等於一次 commit:named rule 內可因 `Then:`、`ltr`/`rtl`、`propagate` 產生多個受控子步驟。
2. **Commit 後錨點重編**:規則可能增刪元素,commit 後所有 AnchorRef 重新編號。**形態括號的位置必須在此正確維護**(呼叫端靠括號把結果拆回成分——見 §4 契約)。
3. **驗證是分級回報,不是 panic**:NCC(禁止跨越聯結)等不變量檢查,產出 error/warn/info/trace 分級診斷資料;交叉聯結是**軟約束**(warn),不阻斷。
4. **決定性**:同層 expression 衝突依來源順序;pattern alternatives 依書寫順序、有序回溯;重複預設 greedy;逐位置掃描依 `ltr`/`rtl`。`prefer-left/right` 只可作為內部 tier 動詞的明示策略,不得取代 Lexurgy 規則 precedence。無隱藏隨機;同輸入同輸出,永遠。

## 4. 對外 API(兩層)

### 門面層(獨立產品:字串進、字串出)
```rust
pub fn change(src: &str, words: &[String],
              start_at: Option<&str>, stop_before: Option<&str>)
    -> Result<Vec<String>, Diags>;
```
獨立使用者只碰這一層,**永遠不接觸 Word 型別**。`start_at`/`stop_before` 讓使用者「跑到某條規則前停下看中間形」——最重要的除錯功能。

### Word 層(嵌入使用:細粒度)
```rust
// 編譯
parse_program(src) -> Result<Program>       // Program = 自足編譯單位(宣告+規則)
parse_word(text, decls) -> Result<Word>

// Word 建構門面(兩種構詞必須是兩個函數,不可混用)
word_empty(level) -> Word
word_concat(parts, brackets) -> Word         // 串接構詞:成分拼接
word_associate(template, melody) -> Result<Word>   // 非串接:tier 聯結(如 k-t-b 填模板)
word_wrap(level, words) -> Word              // 包成 φ/ι/U(連音域)

// 執行(單 stage 單趟;named rule 內可有 Then/Else/scan 子步驟)
run(word, prog, stage, span) -> (Word, Diags)
run_traced(...) -> (Word, Diags, Trace)      // Trace 存 notation 字串(輕);深查用重跑到錨點

// 輸出
surface(word, prog) -> Result<String>        // 純函數
render(word) -> String                       // notation 記法,可再 parse(round-trip)

// 驗證與邊界
check_word(word) -> Diags
check_phonotactics(word, prog) -> Diags
brackets(word) -> &[Bracket]
```

**API 限制**:

1. **門面層不外露 Word**;Word 層不用門面。兩者各自完整。
2. **`word_concat` 與 `word_associate` 是兩個不同函數**——串接構詞(火+車)與非串接構詞(k-t-b 填 CVCVC 模板)是兩種機制,**模板構詞不可實作成串接**,這是紅線。
3. **Program 是自足編譯單位**:一份規則檔 → 一個 Program;`change()` 與 `run()` 都是純函數,不持狀態。

## 5. 三條必守契約(寫進測試)

1. **Round-trip**:`render` 的輸出必須能被 `parse_word` 讀回,得到相同 Word。golden test 一律走 notation 字串比對。
2. **括號穿越**:多個成分拼成大 Word、跑完規則後,`brackets()` 回報的成分邊界必須正確——測試:**拼接 → 跑規則 → 依括號拆回,邊界不錯位**。
3. **規範化內部化**:Unicode NFC 統一是 `parse_*` 的**內部職責**;呼叫者不得預先 normalize(「ã」一碼 vs 兩碼的雙重轉換是 bug)。統一在切分之後、進規則之前完成。

## 6. 可移植性規範(core,違者 CI 紅燈)

本引擎要能編到 WASM(未來在瀏覽器/桌面殼跑),所以:

1. **禁執行緒**(單執行緒);批次跑多個詞的迴圈由呼叫端管,引擎本身不並行。
2. **禁 `std::fs` / `std::time` 直接使用**;需要時經注入的抽象。
3. **禁 panic 作流程控制**:一律 `Result` + `thiserror`;錯誤是分級診斷資料(error/warn/info/trace),檢查器回報而不崩潰。
4. **禁用不可移植依賴**(petgraph/slotmap/rayon 等);表徵用既定的 Span/索引方案。
5. **CI 掛 `wasm32-unknown-unknown` target**;每個 PR 過。

## 7. 開發要求

1. **先讀規格再寫碼**:動某模組前讀對應規格章節;動工前查測試案例索引,知道該模組的驗收案例。
2. **每一步有測試出口**:開發順序以「哪個範例綠燈」為節點(範例集 8.1 tonogenesis → 8.6 Bantu Scan),不做無綠燈定義的階段。
3. **測試命名對齊範例/決策編號**:`tonogenesis_8_1`、`ncc_soft_constraint_d7`——紅燈能直接回溯規格條文。
4. **notation 是共同語言**:斷言表徵狀態時,優先用 `render` 的字串比對(如 `"H~μ0~μ1 (L)@2"`),與規格記法一致。
5. **原語優先、動詞組合**:六個表徵原語(associate/delink/insert/delete/dominate/release)是基礎;具名動詞(spread/dock/shift/fill/merge/parse…)一律由原語組合,**不得另闢狀態**。
6. **proptest 不變量**:每個原語附性質測試(commit 後 NCC 完備、associate 後浮游數守恆、dominate 後音節覆蓋完備…)。
7. **Lexurgy 黑盒相容測試 + 分歧白名單**:與 Lexurgy 比對;預期不同的案例標明「原因 + 決策編號」,不是靜默通過。
8. **Commit 格式**:`step<k>: <摘要>`;引入新決策時前綴決策編號並更新決策表。

### 7.1 功能來源與狀態標記

所有 roadmap、issue、測試白名單與規格 TODO 必須使用以下標記,不得只寫「未支援」:

| 標記 | 意義 | 必填說明 |
|---|---|---|
| `[L-MISS]` | Lexurgy 原生功能,尚未實作 | 對應的 Lexurgy 語法/測試與預定階段 |
| `[T-MISS]` | tshiat-un 新增功能,尚未實作 | 使用情境、API 契約與驗收測試 |
| `[L-ARCH]` | Lexurgy 原生功能,但刻意改用 tshiat-un 架構 | 保留的外部語意、內部映射與決策編號 |

`[L-ARCH]` 不等於不相容:預設要求外部結果與 Lexurgy 一致,只有列入「原因 + 決策編號」白名單者才可不同。尚未完成可合併標成 `[L-ARCH/MISS]`;刻意延後且不阻擋目前里程碑可加 `/deferred`。

已決定的 `[L-ARCH]`:

- Lexurgy `$Feature`/`$`/`$$` 在 `.qy` 分別映射為預設 feature-variable identity/`#`/`##`;`.qy` 的 canonical 變數可寫 α/β/γ,ASCII 別名 `\a\`/`\b\`/`\g\` 於解析時 canonicalize 到同一 identity;匯入器負責轉換。
- simultaneous/`Then:`/`Else:` 保留 Lexurgy 外部語意,內部使用 `Simultaneous`/`Sequential`/`FirstMatching` block tree 與 snapshot/actions/commit;`Else:` 依 matched/non-null 短路,不依 Word 是否改變。
- `ltr`/`rtl` 使用受控 micro-commit;`propagate` 使用固定點、循環與上限偵測。
- Lexurgy phrase/word break 映射到 prosodic domains、`##` seam 與 brackets,不是普通空白字元。
- syllable/syllable feature/stress lowering 到 prosody/melody tiers,不建立第二套表徵或規則引擎。
- Deromanizer/Romanizer 是管線邊界 block;spell-out 永遠保持純函數。

### 7.2 到 facade API 完成前的實作階段

1. **Block IR(Stage 1 已實作)**:`[L-ARCH]` IR 固定為 `Simultaneous`/`Sequential`/`FirstMatching`,以 snapshot/actions/commit 執行；`propagate` 為正交 wrapper。已驗收 identity rewrite 仍阻擋 `Else:`、`word` stage 每個 pword 獨立選支、平坦層混用 `Then:`/`Else:` 報錯、`.lsc → .qy` 保留平坦 block、跨 branch/domain 的 melody `Insert` 維持空間順序與重複數量,以及刪空 domain 後 `Then:` 的浮游 melody 仍保有原 domain identity；`[L-MISS]` 括號巢狀留給 group 階段。
2. **Segmental matcher/emitter**:`[L-ARCH]` capture 已實作,qy 拼法為 `X%1`／`(…)%1`／`{…}%1` 定義、`%1` 引用(qy 不用 `$`;匯入器把 Lexurgy `$1`／`~$1` 都轉為 `%1`,`~` 保留給聯結),引用可先於定義、整條規則一起求解,`%1<tier>` 在匹配側另比對 tier 聯結值(沿用 §2.7 的 `<tier>` 記法);`[L-MISS]` `$.1`(連音節結構複製)、輸出側 `%1<tier>` 複製自主音段、capture 以外的 group、數值量詞、matrix 外 negation/exact、`Element`、`$$` 結構輸出;`[L-ARCH]` Match IR 與 Emit IR 分離。Feature-variable binding 的「變數 identity + Feature」雙鍵、互不混淆的 α/β/γ、ASCII canonical aliases `\a\`/`\b\`/`\g\`，以及一般化 `\<ASCII letter>\` parser 已實作並有交換／混寫測試。
3. **規則模式**:`[L-MISS]` `ltr`/`rtl`、`defer`/規則引用、`cleanup`/`off`、`report`;`[L-ARCH]` cleanup 由 runner 排程,report 降為 trace checkpoint。
4. **Word/stage API**:`[T-MISS]` `word_empty`/`word_concat`/`word_associate`/`word_wrap`/`brackets` 與 caller-selected `run(stage, span)`;`[L-ARCH]` 跨詞結構使用 phrase domains 與 seams。
5. **Notation/diagnostics**:`[T-MISS]` `parse_word`、完整 `render` round-trip、輕量 `run_traced`、`check_phonotactics`、聚合 `Diags`、切分後 NFC。
6. **Facade**:`[T-MISS]` `parse_program`/明確 dialect entry、`change`、`start_at`/`stop_before`、批次錯誤契約、WASM/API integration tests。完成此階段才稱 API 完成;API 完成不宣稱完整 Lexurgy 相容。

API 後可明確暫緩,但仍須保留可定位診斷:`[L-MISS/deferred]` 中間羅馬化 `Romanizer-<name>`(`Deromanizer:`/`Romanizer:` 管線邊界 block 已實作)、進階 floating/first Diacritic;`[L-ARCH/MISS/deferred]` Lexurgy `Syllables:`、syllable feature、stress 匯入 lowering。後者延後的是**相容前端**,不是新增獨立 syllable/stress 語法。

### 7.3 Lauturgie 參考界線

可參考 Lauturgie 的 `parse → AST → compiler IR → reference VM/可選 FST` 分層、block tree、Match/Emit 分離、保守 eligibility、VM/FST A/B 與 Lexurgy differential/fuzz 測試。採用原則:

1. tshiat-un 的 action executor 先成為完整 reference executor;語意未穩定前不以 FST 取代。
2. FST/最佳化只接受可證明相容的 regular subset;captures、variables、syllables、filters、`propagate`、block tree、multi-word 可留在 reference executor。
3. 不照搬 Rayon 或核心平行批次;平行化若需要只能在 CLI/host 層。
4. `Program` 維持不可變、自足、可重現;未來惰性 DFA cache 必須放在可選 `RunnerCache`,不能讓 `change()`/`run()` 暗藏跨呼叫狀態。
5. Lauturgie 與本專案皆為 GPL-3 系列;若直接引用程式碼,仍須保留來源、著作權與衍生紀錄。優先借鑑公開架構與測試策略。

## 8. 紅線速查(review 重點盯)

| 別讓它發生 | 為什麼 |
|---|---|
| Word 被當成儲存單位長期持有 | 它是臨時處理單位 |
| 相鄰判斷沒指明 tier | 相鄰是 tier 相對的 |
| `word_associate` 被實作成串接 | 非串接構詞 ≠ 串接 |
| spell-out 裡出現 rewrite/search | spell-out 是純函數 |
| Scan 長成通用查詢語言 | Scan 是受控非正則點 |
| 自訂 inline `else`,把 `Else:` 當逐位置 fallback,或以 Word 是否改變判斷命中 | 同位置 fallback 用 simultaneous precedence;Lexurgy `Else:` 依 matched/non-null 短路,identity rewrite 也算命中 |
| 同一平坦 block 混用 `Then:` 與 `Else:` | Lexurgy 要求以括號明示巢狀;group 未實作前必須報錯 |
| 把 `Then:` 當條件分支,或省略其中間 commit | `Then:` 是序列邊界,後段必須讀到前段結果 |
| 以 Feature 名稱代替變數 identity,讓 α/β/γ 共用 binding | 特徵變數 identity 必須獨立;ASCII aliases 先 canonicalize 再綁定 |
| syllable/stress 長出第二套 AST、Word 欄位或 matcher | 一律 lowering 到 prosody/melody tiers |
| 檢查器 panic | 一律分級診斷回報 |
| 引入執行緒或 petgraph | 破壞 WASM 可移植性 |

---

**核心精神**:tshiat-un 的價值是**表徵夠力**(自體段/韻律/非串接都能表達)且**每次執行可獨立驗證、可重現**。你寫的每一行,維護或侵蝕這兩件事。
