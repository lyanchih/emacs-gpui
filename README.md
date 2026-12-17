# emacs-gpui

在圖形版 Emacs 的右側分割區嵌入原生 GPUI Markdown 與 HTML 預覽。左側維持原本的 major mode、輸入法、Undo 和快捷鍵。預覽 pane 是 X11 子視窗，Markdown 使用 GPUI，HTML 使用 WebKitGTK。

![Emacs 31.1 X11 實際執行畫面](examples/preview.png)

## 快速開始

在專案根目錄執行 `make demo`。它會建置 Rust 程式，用獨立的 `emacs -Q` 開啟 [示範文件](examples/demo.md)。試著修改左側標題、拖動分隔線，或在圖片下插入文字。

需要 Linux、圖形版 X11 Emacs 29.1 以上、Rust 2024 工具鏈及可用的 GPUI 圖形環境。預設從 crates.io 下載 Rust 依賴。若要改用本機 gpui-kit，請在 Cargo.toml 切換 gpui-kit 的註解並執行 cargo build 更新鎖檔。無需修改 Emacs、GPUI 或 gpui-kit。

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

若已 clone 專案，請更新 main 分支的 Lisp 檔。否則請從[對應版本的原始碼](https://github.com/lyanchih/emacs-gpui/blob/main/lisp/emacs-gpui.el) 下載 `emacs-gpui.el`，放到 `~/repos/emacs-gpui/lisp/`。也可以用 `cargo build --locked` 自行編譯。將以下設定加入 `init.el`，依實際位置調整 `:load-path`。

```elisp
(use-package emacs-gpui
  :ensure nil
  :load-path "~/repos/emacs-gpui/lisp"
  :commands (gpui-preview
             gpui-markdown-preview-mode
             gpui-html-preview-mode
             gpui-preview-close)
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

## TRAMP 遠端文件

請搭配更新後的執行檔與 Lisp 檔。以 `C-x C-f /ssh:user@host:/project/README.md` 或 `index.html` 開啟文件，再用 `M-x gpui-preview`。Emacs 透過 TRAMP 讀取資源，預覽程序只在本機執行。若曾安裝舊版，請重新下載 Release 附件，或執行 `cargo build --locked` 並將 `gpui-program` 指向更新後的執行檔。

- 每個預覽使用獨立的本機暫存目錄。支援文件所在目錄及子目錄內的相對路徑圖片、外部 CSS、JS 和 CSS 引用的字型、圖片。每次掃描最多處理 128 個路徑，每檔上限 16 MiB。首次同步讀取可能需要等待網路。
- 只掃描靜態引用，動態生成的 URL、絕對檔案路徑、目錄外的檔案不會自動下載。若外部資源本身有修改，關閉再開啟預覽即可清除快取並重新抓取。
- WebKit 使用專用的 `gpui-cache://document/` 來源。遠端 HTML 仍可執行腳本並存取網路，只預覽可信文件。
- `make test-tramp` 使用本機 shell 作為 TRAMP 測試傳輸，不需 SSH 帳密。

## 實作與測試

Elisp 透過換行分隔的 JSON 傳送文件、預覽區幾何、捲動和控制命令。Rust 取得 GPUI 的原生 XID，以 `ReparentWindow` 掛至 Emacs frame 的 `window-id`，依 `window-inside-pixel-edges` 調整範圍，保留 mode line。每 100 ms 檢查版面，僅在變動時傳送幾何。GPUI 直接繪製並處理滑鼠事件，正式路徑沒有截圖或 PNG 傳輸。

`make check` 執行格式、Clippy 和 Elisp 位元組編譯檢查。`make test` 另開暫時的圖形 Emacs，用 `xwininfo` 檢查父子關係與幾何，並透過 `xwd` 比較測試視窗像素。測試時保持視窗可見。失敗時查看 `*GPUI log*`，確認 `M-: window-system` 為 `x`。純終端和 PGTK 原生 Wayland 不支援此嵌入方式。
