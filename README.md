# emacs-gpui

在圖形版 Emacs 的右側分割區嵌入原生 GPUI Markdown 與 HTML 預覽。左側維持原本的 major mode、輸入法、Undo 和快捷鍵。預覽 pane 是 X11 子視窗，Markdown 使用 GPUI，HTML 使用 WebKitGTK。

![Emacs 31.1 X11 實際執行畫面](examples/preview.png)

## 快速開始

在專案根目錄執行 `make demo`。它會建置 Rust 程式，用獨立的 `emacs -Q` 開啟 [示範文件](examples/demo.md)。試著修改左側標題、拖動分隔線，或在圖片下插入文字。

需要 Linux、圖形版 X11 Emacs 29.1 以上、Rust 2024 工具鏈及可用的 GPUI 圖形環境。預設從 crates.io 下載 Rust 依賴。若要改用本機 gpui-kit，請在 Cargo.toml 切換 gpui-kit 的註解並執行 cargo build 更新鎖檔。無需修改 Emacs、GPUI 或 gpui-kit。

## Google 搜尋 AI 模式

執行 `make demo-google`，或載入更新後的 `emacs-gpui.el`，將 `gpui-program` 指向新編譯的執行檔，再執行 `M-x gpui-google`。每個分頁各自保留草稿、閱讀位置及背景 WebKit 網頁。

預設 **Chat** 模式由 GPUI 顯示對話、輸入框和游標。按 `i` 或點輸入框後，使用 Emacs 的文字編輯和輸入法，`C-j` 換行，`RET` 或 **Send** 才將整段問題填入 [Google AI Mode](https://www.google.com/ai) 並點擊送出。找不到輸入框或按鈕時會保留草稿。網頁內容有變動時，GPUI 約每 350 毫秒同步一次純文字區塊。送出狀態代表已點擊網頁按鈕，若未見回答請先查看原頁再重試。

按 `C-c v` 或點 **Browser** 可查看及操作原始網頁，點 **Chat** 返回。帳號登入分頁固定使用瀏覽器模式。

![Browser 模式的早期畫面，顯示兩個分頁和 Google 原始輸入框](examples/google.png)

| 模式 | 按鍵 | 操作 |
| --- | --- | --- |
| 閱讀 | `C-c t` / `C-c k` | 新增 / 關閉分頁。關閉最後一個分頁時開啟空白對話 |
| 閱讀 | `TAB` / `Shift-TAB` | 下一個 / 上一個分頁 |
| 閱讀 | `C-c b` / `M-1` 到 `M-9` | 展開可點選的分頁清單 / 指定分頁 |
| 閱讀 | `i` 或 `RET` | 進入問答模式 |
| 問答 | `Esc` 或 `C-g` | 回到閱讀模式 |
| 問答 | `Ctrl-TAB` / `Ctrl-Shift-TAB` / `Alt-1` 到 `Alt-9` | 切換分頁並回到閱讀模式 |
| 閱讀 | `n` / `p` | 下一題 / 上一題 |
| 閱讀 | `j` / `k` 或上下鍵 | 下一個 / 上一個區塊 |
| 閱讀 | `PageDown` / `PageUp` | 聊天模式跳六個區塊，瀏覽器模式捲動一頁 |
| 閱讀 | `w` 或 `M-w` | 複製目前區塊，瀏覽器模式也可複製選取文字 |
| 閱讀 | `M-←` / `M-→` / `g` | 上一頁 / 下一頁 / 重新載入 |
| 閱讀 | `C-c l` | 在新分頁開啟 Google 帳號登入 |
| 閱讀 | `q` | 關閉整個瀏覽器 |

點選 **Sign in** 後，確認工具列顯示 `https://accounts.google.com` 再於網頁內登入。登入後切回對話並按 `g` 重新載入。所有分頁共用專用的 WebKit 網站資料與 cookies，預設位於 `~/.local/share/emacs-gpui/google/`，與 HTML 預覽及日常瀏覽器分開。關閉 buffer 會結束分頁，不會清除 Google 帳號的搜尋記錄。

Google 可能限制內嵌瀏覽器登入或 AI 模式的可用性。送出、問答辨識和同步依賴網頁結構。若內容不完整或需查看引用連結、圖表及原始排版，可切換到 Browser。

## HTML 與共用入口

執行 `make demo-html` 開啟 [HTML 範例](examples/demo.html)。在自己的 Emacs 中使用 `M-x gpui-preview`，根據 HTML major mode 或 .html、.htm、.xhtml 副檔名選擇 HTML，其餘預設 Markdown。再次執行即可關閉。也可用 `M-x gpui-html-preview-mode` 強制選用 HTML。不同來源 buffer 可同時開啟，各自更新及關閉。

HTML 使用 WebKitGTK 4.1 WebView（src/web.rs），需要 GTK3、WebKitGTK 4.1 開發套件。預覽會執行 JavaScript、套用 CSS 並允許網路請求，只開啟可信文件。每次更新會重新載入整頁，表單和 JavaScript 狀態會重設。瀏覽環境為暫時性。gpui-remote-images 只控制 Markdown。

### 擴充預覽類型

- Elisp 的 `gpui--toggle` 接受 minor mode 和格式名稱，統一管理程序、分割、編輯與捲動同步。新增 minor mode 後可在 `gpui-preview` 加入自動判斷。
- Rust 的 `src/main.rs` 管理 X11、視窗和通訊，將內容命令交給 `src/preview.rs`。新增文字格式時擴充 `Format::parse` 和 `Preview::new`，由 `--format=名稱` 選用。若需要其他元件，可在預覽模組實作自己的渲染及內容命令。

## 載入自己的 Emacs

從 [GitHub Releases](https://github.com/lyanchih/emacs-gpui/releases) 下載 Linux x86-64 執行檔 `emacs-gpui` 和 `SHA256SUMS`。在下載目錄執行下列指令。使用預編譯版本仍需要 X11、GTK3 和 WebKitGTK 4.1 執行環境。

```sh
sha256sum -c SHA256SUMS &&
  install -Dm755 emacs-gpui "$HOME/.local/bin/emacs-gpui"
```

若已 clone 專案，請更新 main 分支的 Lisp 檔。否則請從[對應版本的原始碼](https://github.com/lyanchih/emacs-gpui/blob/v0.2.0/lisp/emacs-gpui.el) 下載 `emacs-gpui.el`，放到 `~/repos/emacs-gpui/lisp/`。也可以用 `cargo build --locked` 自行編譯。將以下設定加入 `init.el`，依實際位置調整 `:load-path`。

```elisp
(use-package emacs-gpui
  :ensure nil
  :load-path "~/repos/emacs-gpui/lisp"
  :commands (gpui-preview
             gpui-markdown-preview-mode
             gpui-html-preview-mode
             gpui-preview-close
             gpui-google gpui-open gpui-git gpui-image gpui-json gpui-cbor gpui-json-buffer gpui-jtop)
  :bind (("C-c g p" . gpui-preview)
         ("C-c g q" . gpui-preview-close))
  :custom
  (gpui-update-delay 0.1)
  (gpui-follow-scroll t)
  (gpui-remote-images nil))
```

按 `C-c g p` 開關預覽，按 `C-c g q` 關閉。

- 鍵盤留給 Emacs。滑鼠在預覽區內直接交給 GPUI，可選取文字、滾動及點擊 HTTP(S) 連結。
- 選取後用 `M-x gpui-preview-copy` 複製到系統剪貼簿，或用 `C-x o` 選中預覽 pane 再按 `M-w`。
- 在預覽 pane 按 `q` 或執行 `M-x gpui-preview-close` 關閉。刪除預覽分割區、關閉來源或預覽 buffer 都會結束對應程序。
- 預覽被其他 buffer 遮住時會隱藏。切回預覽 buffer 後恢復。每個來源有獨立程序，支援在啟動它的 frame 內呈現一個預覽位置。
- 圖片相對路徑以啟動時來源 buffer 的 `default-directory` 為準，支援本機檔案和 `file://`。文件可引用本機圖片，請留意文件來源。Markdown 遠端圖片預設關閉，信任文件時可先設定 `(setq-local gpui-remote-images t)` 再啟動預覽。
- `gpui-update-delay` 預設為 0.1 秒。停止輸入後將 UTF-8 全文經 stdin 傳到常駐程序，不需存檔。超大文件仍有序列化與傳輸成本。
- `gpui-follow-scroll` 預設開啟。來源捲動依可見文字位置比例單向同步，圖片和表格高度會影響準確度。設為 nil 可獨立閱讀。
- `gpui-program` 可指定執行檔。未指定時依序尋找 `~/.local/bin/emacs-gpui`、專案內較新的 release 或 debug 版本、Emacs 的 `exec-path`。如要最佳化建置可用 `cargo build --release --locked`。

## 獨立 GPUI 工具

v0.2.0 新增四個獨立工具。請搭配同版 Lisp 和執行檔。每個工具會在目前視窗開啟自己的 buffer，原本的 buffer 仍會保留。

| 指令 | 用途 | 操作 |
| --- | --- | --- |
| `M-x gpui-jtop` | Linux CPU、記憶體、負載、網路、GPU、程序 | 在 SSH TRAMP buffer 中沿用主機，或用 `C-u M-x gpui-jtop` 輸入 SSH 別名。輸入空字串選本機 |
| `M-x gpui-image` | GPUI 圖片檢視器 | 滾輪或 `+`、`-` 縮放，拖曳或方向鍵平移，`0` 恢復適應視窗 |
| `M-x gpui-git` | 本機或 SSH TRAMP Git 倉庫，用 C-u 選其他目錄 | RET 查看提交，d 看工作目錄與暫存區，1–4 分層展開，RET 跳至程式碼 |
| `M-x gpui-json` | Dired 直接開啟游標所在檔案，其他模式從 `default-directory` 選檔 | `RET` 或 ← → 收合、展開物件與陣列，搜尋包含收合的節點。`c` 複製 JSON Pointer，`v` 複製純量內容。`gpui-json-buffer` 可在任何 major mode 讀取快照 |
| `M-x gpui-cbor` | 選檔方式同 `gpui-json` | 以樹狀檢視 CBOR，操作同 JSON，位元組字串以十六進位顯示 |

- `cargo build --locked` 會一併產生 `gpui-cbor`，它會呼叫同目錄的 `emacs-gpui --format=cbor`，沿用 Emacs 的視窗控制協定。
- `q` 關閉並停止程序，`g` 重新讀取或重新連線。切換到其他 buffer 時工具暫時隱藏，監控仍持續。
- Git、JSON 和 CBOR 支援方向鍵、Page Up/Down、Home、End 與滾輪。`/` 搜尋已載入的資料，清空輸入可取消篩選。
- 圖片、JSON 和 CBOR 檔案透過 TRAMP 複製至本機暫存目錄，關閉後清除。從編輯區開啟的 JSON 是當次快照，編輯後重新執行指令取得新版本。樹狀索引最多 500,000 個節點及 64 MiB 的路徑字串。
- 監控由 Rust 直接啟動本機程序或持續的 OpenSSH 連線。系統監控使用 Linux `/proc`、`awk` 和 `ps`，Jetson 優先讀取 `tegrastats`（搭配 `timeout`），其他 NVIDIA 主機使用 `nvidia-smi`。GPU 資料取決於主機工具與權限。程序 CPU 欄為 `ps` 的生命週期平均用量。
- 在 SSH TRAMP buffer 執行 `gpui-jtop` 會沿用目前主機。遠端監控及 Git 使用 SSH BatchMode，需事先設定主機金鑰、SSH agent 或金鑰驗證。自訂連接埠與跳板請使用 `~/.ssh/config` 中的別名。

### Git 分層 diff

在倉庫任一子目錄執行 `M-x gpui-git`。預設顯示跨分支最近 10,000 筆提交。從 log 按 `RET` 看提交的 diff，按 `d` 看目前的 Unstaged 和 Staged 變更。要只看某個檔案，先按 `TAB` 切換到狀態清單，再選檔按 `RET`。未追蹤檔案會直接開啟。從 log 按 `D` 仍可用 Emacs 的 `diff-mode` 閱讀提交。

| 按鍵 | GPUI diff |
| --- | --- |
| `1`、`2`、`3`、`4` | 只調整目前區塊。依序顯示到變更群組、檔案、差異區塊（hunk）、逐行內容。目標層級較淺時會收合對應的上層，游標回到該標題。 |
| `M-1`、`M-2`、`M-3`、`M-4` | 對整份 diff 中同階的區塊套用相同層級。程式碼行視為所屬 hunk 的一部分。 |
| `n` / ↓、`p` / ↑ | 選擇下一列、上一列 |
| `f` | 從 log 或狀態清單進入選取項目的 diff |
| `b` 或 `u` | 返回原清單，還原選取位置和篩選條件 |
| → | 展開目前項目，已展開時進入第一個子項目 |
| ← | 收合目前項目，已收合或在程式碼行時回到上層 |
| `TAB` | 切換目前項目的展開狀態 |
| `RET` | 在其他視窗開啟該行。選檔案或 hunk 時定位第一處變更，替換區塊優先選新行 |
| `/`、`c` | 搜尋所有層級、複製檔案路徑 |

例如在 hunk 上按 `3` 只收合該 hunk，按 `4` 再展開。按 `M-3` 或 `M-4` 則一起收合或展開所有 hunk，原本收合的檔案保持收合。在變更群組上按 `M-4` 可展開整份 diff。從 log 或狀態清單也可以直接按數字開啟指定層級。

綠色表示新增，紅色表示刪除，Old 和 New 欄分別顯示變更前後的行號。刪除行會開啟唯讀 Git blob。若提交或暫存區的指定行與目前檔案內容不同，也會顯示該版 blob。合併提交與第一個父提交比較。重新命名拆成刪除及新增，子模組不展開，尚未解決的衝突請先跳過並從狀態清單選其他檔案。

SSH TRAMP buffer 可以直接執行 `M-x gpui-git`，也可以呼叫 `(gpui-git "/ssh:dev@server:/srv/project/")`。遠端需要 Git。Rust 透過 OpenSSH BatchMode 在遠端取得 log、狀態和選定的 diff，不複製整個倉庫。按 `RET` 時由 Emacs 透過原本的 TRAMP 路徑讀檔或取回指定 blob。自訂埠或跳板請用 SSH 別名。`make test-git` 用暫存 Git 倉庫、模擬 SSH 和本機 TRAMP 傳輸測試行號及展開操作。

也能直接從 Elisp 呼叫共用入口。

```elisp
(gpui-open 'jtop :host "gpu-server")
(gpui-git "/ssh:dev@server:/srv/project/")
(gpui-open 'image :file "~/pictures/demo.png")
(gpui-open 'json :text "{\"tokens\":[10,20,30]}")
```

## TRAMP 遠端文件

請搭配更新後的執行檔與 Lisp 檔。以 `C-x C-f /ssh:user@host:/project/README.md` 或 `index.html` 開啟文件，再用 `M-x gpui-preview`。Emacs 透過 TRAMP 讀取資源，預覽程序只在本機執行。若曾安裝舊版，請重新下載 Release 附件，或執行 `cargo build --locked` 並將 `gpui-program` 指向更新後的執行檔。

- 每個預覽使用獨立的本機暫存目錄。支援文件所在目錄及子目錄內的相對路徑圖片、外部 CSS、JS 和 CSS 引用的字型、圖片。每次掃描最多處理 128 個路徑，每檔上限 16 MiB。首次同步讀取可能需要等待網路。
- 只掃描靜態引用，動態生成的 URL、絕對檔案路徑、目錄外的檔案不會自動下載。若外部資源本身有修改，關閉再開啟預覽即可清除快取並重新抓取。
- WebKit 使用專用的 `gpui-cache://document/` 來源。遠端 HTML 仍可執行腳本並存取網路，只預覽可信文件。
- `make test-tramp` 使用本機 shell 作為 TRAMP 測試傳輸，不需 SSH 帳密。

## 實作與測試

Elisp 透過換行分隔的 JSON 傳送文件、預覽區幾何、捲動和控制命令。Rust 取得 GPUI 的原生 XID，以 `ReparentWindow` 掛至 Emacs frame 的 `window-id`，依 `window-inside-pixel-edges` 調整範圍，保留 mode line。每 100 ms 檢查版面，僅在變動時傳送幾何。GPUI 直接繪製並處理滑鼠事件，正式路徑沒有截圖或 PNG 傳輸。

`make check` 執行格式、Clippy 和 Elisp 位元組編譯檢查。`make test` 另開暫時的圖形 Emacs，用 `xwininfo` 檢查父子關係與幾何，並透過 `xwd` 比較測試視窗像素。測試時保持視窗可見。失敗時查看 `*GPUI log*`，確認 `M-: window-system` 為 `x`。純終端和 PGTK 原生 Wayland 不支援此嵌入方式。

執行 `cargo test --locked` 驗證解析及導覽邏輯。`make test-apps` 測試圖片與系統監控，`make test-inspect` 測試 Git 和 JSON 清單，`make test-git` 測試分層 diff 與行號跳轉。測試使用本機模擬 SSH 及 TRAMP 傳輸。
