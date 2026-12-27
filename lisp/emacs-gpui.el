;;; emacs-gpui.el --- Native X11 document preview -*- lexical-binding: t; -*-

;; Package-Requires: ((emacs "29.1"))

;;; Commentary:
;; M-x gpui-preview opens a live GPUI pane to the right.

;;; Code:
(require 'cl-lib)
(require 'json)
(require 'url-util)
(require 'url-parse)
(require 'tab-line)
(require 'subr-x)

(defgroup emacs-gpui nil "Native GPUI document preview." :group 'applications)
(defconst gpui--root (expand-file-name "../" (file-name-directory
                                            (or load-file-name buffer-file-name))))
(defcustom gpui-program nil
  "Renderer executable.  Nil checks ~/.local/bin before local builds and PATH."
  :type '(choice (const nil) file))
(defcustom gpui-update-delay 0.1 "Delay in seconds after the last edit." :type 'number)
(defcustom gpui-remote-images nil
  "Allow HTTP image requests for trusted documents at renderer startup."
  :type 'boolean)
(defcustom gpui-follow-scroll t
  "Scroll the preview proportionally when the source scrolls." :type 'boolean)

(defvar-local gpui--source nil)
(defvar-local gpui--preview nil)
(defvar-local gpui--process nil)
(defvar-local gpui--geometry nil)
(defvar-local gpui--timer nil)
(defvar-local gpui--edit-timer nil)
(defvar-local gpui--scroll-timer nil)
(defvar-local gpui--last-start nil)
(defvar-local gpui--host nil)
(defvar-local gpui--pane nil)
(defvar-local gpui--active-mode nil)

(defun gpui--executable ()
  (or (cl-find-if
       (lambda (file) (and (file-regular-p file) (file-executable-p file)))
       (if gpui-program
           (list (expand-file-name gpui-program))
         (cons (expand-file-name "~/.local/bin/emacs-gpui")
               (sort (mapcar (lambda (build)
                               (expand-file-name (concat "target/" build "/emacs-gpui")
                                                 gpui--root))
                             '("release" "debug"))
                     #'file-newer-than-file-p))))
      (unless gpui-program (executable-find "emacs-gpui"))
      (user-error "Install emacs-gpui in ~/.local/bin, run cargo build or set gpui-program")))

(defun gpui--send (&rest message)
  (when (process-live-p gpui--process)
    (process-send-string gpui--process (concat (json-serialize message) "\n"))))

(defvar-local gpui--cache nil)
(defvar-local gpui--remote-root nil)

(defun gpui--references (text)
  "Collect static Markdown, HTML and CSS asset references in TEXT."
  (let ((case-fold-search t) refs)
    (dolist (regexp '("!\\[[^]\n]*\\]([ \t]*<?\\([^ \t\n)>]+\\)"
                      "^\\s-*\\[[^]\n]+\\]:[ \t]*<?\\([^ \t\n>]+\\)"
                      "\\_<\\(?:src\\|href\\|poster\\)\\s-*=\\s-*[\"']\\([^\"']+\\)"
                      "\\(?:url(\\|@import[ \t]+\\)[ \t]*[\"']?\\([^\"')\n]+\\)"))
      (let ((start 0))
        (while (string-match regexp text start)
          (push (match-string 1 text) refs)
          (setq start (match-end 0)))))
    (delete-dups refs)))

(defun gpui--asset-name (ref directory)
  "Normalize REF below the cache, without invoking TRAMP on document input."
  (let* ((name (decode-coding-string
                (url-unhex-string (car (split-string ref "[?#]"))) 'utf-8))
         (default-directory gpui--cache))
    (when (and (not (string-match-p "[:\\\\\0\n\r]" name))
               (not (string-match-p "^[~/]" name))
               (member (downcase (or (file-name-extension name) ""))
                       '("png" "jpg" "jpeg" "gif" "svg" "webp" "avif" "ico"
                         "css" "js" "mjs" "woff" "woff2" "ttf" "otf")))
      (let ((path (expand-file-name name directory)))
        (when (string-prefix-p gpui--cache path)
          (substring path (length gpui--cache)))))))

(defun gpui--cache-assets (text)
  "Mirror static dependencies once per preview, including nested CSS URLs."
  (let ((queue (mapcar (lambda (ref) (cons ref gpui--cache))
                       (gpui--references text)))
        (seen (make-hash-table :test #'equal)))
    (while (and queue (< (hash-table-count seen) 128))
      (pcase-let* ((typed (pop queue))
                   (name (gpui--asset-name (car typed) (cdr typed))))
        (when (and name (not (gethash name seen)))
          (puthash name t seen)
          (let ((dest (concat gpui--cache name))
                (src (concat gpui--remote-root name)))
            (condition-case err
                (unless (file-exists-p dest)
                  (when (and (file-regular-p src)
                             (file-in-directory-p (file-truename src) gpui--remote-root)
                             (<= (file-attribute-size (file-attributes src)) (* 16 1024 1024)))
                    (make-directory (file-name-directory dest) t)
                    (copy-file src dest)
                    (when (string-suffix-p ".css" name t)
                      (dolist (ref (with-temp-buffer
                                     (insert-file-contents dest)
                                     (gpui--references (buffer-string))))
                        (push (cons ref (file-name-directory dest)) queue)))))
              (file-error (message "GPUI asset %s: %s" name (error-message-string err))))))))))

(defun gpui--document (source)
  (when (buffer-live-p source)
    (with-current-buffer source
      (setq gpui--edit-timer nil)
      (save-restriction
        (widen)
        (let ((text (buffer-substring-no-properties (point-min) (point-max))))
          (when gpui--cache (save-match-data (gpui--cache-assets text)))
          (gpui--send :op "document" :text text))))))

(defun gpui--changed (&rest _)
  (when gpui--edit-timer (cancel-timer gpui--edit-timer))
  (setq gpui--edit-timer
        (run-at-time gpui-update-delay nil #'gpui--document (current-buffer))))

(defun gpui--xid (frame)
  (let ((id (frame-parameter frame 'window-id)))
    (cond ((integerp id) id)
          ((string-prefix-p "0x" id) (string-to-number (substring id 2) 16))
          (t (string-to-number id)))))

(defun gpui--bounds (win)
  (pcase-let ((`(,x ,y ,right ,bottom) (window-inside-pixel-edges win)))
    (when (and (> right x) (> bottom y))
      (list (gpui--xid (window-frame win)) x y (- right x) (- bottom y)))))

(defun gpui--scroll (source)
  (when (buffer-live-p source)
    (with-current-buffer source
      (setq gpui--scroll-timer nil)
      (when-let* ((gpui-follow-scroll)
                  (win (get-buffer-window source gpui--host)))
        (save-restriction
          (widen)
          (let* ((start (window-start win))
                 (end (window-end win t))
                 (range (- (buffer-size) (- end start))))
            (gpui--send :op "scroll" :ratio (/ (float (1- start)) (max 1 range)))))))))

(defun gpui--sync (source)
  (when (buffer-live-p source)
    (with-current-buffer source
      (when (and gpui--active-mode (frame-live-p gpui--host))
        (let* ((win (get-buffer-window gpui--preview gpui--host))
               (bounds (and win (gpui--bounds win)))
               (editor (get-buffer-window source gpui--host)))
          (unless (equal bounds gpui--geometry)
            (if bounds
                (pcase-let ((`(,parent ,x ,y ,w ,h) bounds))
                  (gpui--send :op "place" :parent parent :x x :y y :width w :height h))
              (gpui--send :op "hide"))
            (setq gpui--geometry bounds))
          (cond (win (setq gpui--pane win))
                ((and gpui--pane (not (window-live-p gpui--pane)))
                 (gpui--disable)))
          (when (and bounds editor gpui-follow-scroll (process-get gpui--process 'xid)
                     (not (equal gpui--last-start (window-start editor))))
            (setq gpui--last-start (window-start editor))
            (when gpui--scroll-timer (cancel-timer gpui--scroll-timer))
            (setq gpui--scroll-timer
                  (run-at-time 0.1 nil #'gpui--scroll source))))))))

(defun gpui-preview-copy ()
  "Copy selected GPUI text to the system clipboard."
  (interactive)
  (with-current-buffer (or gpui--source (current-buffer)) (gpui--send :op "copy")))

(defun gpui-preview-close ()
  "Close the GPUI preview."
  (interactive)
  (with-current-buffer (or gpui--source (current-buffer)) (gpui--disable)))

(defun gpui--preview-killed ()
  (when (buffer-live-p gpui--source)
    (with-current-buffer gpui--source
      (setq gpui--preview nil)
      (gpui--disable))))

(define-derived-mode gpui-preview-mode special-mode "GPUI"
  "Container for the native preview."
  (setq-local cursor-type nil)
  (add-hook 'kill-buffer-hook #'gpui--preview-killed nil t))
(keymap-set gpui-preview-mode-map "q" #'gpui-preview-close)
(keymap-set gpui-preview-mode-map "M-w" #'gpui-preview-copy)

(defun gpui--frame-deleted (frame)
  (dolist (source (buffer-list))
    (with-current-buffer source
      (when (eq frame gpui--host)
        (gpui--disable)))))
(add-hook 'delete-frame-functions #'gpui--frame-deleted)

(defun gpui--stop ()
  (remove-hook 'kill-buffer-hook #'gpui--stop t)
  (remove-hook 'change-major-mode-hook #'gpui--stop t)
  (remove-hook 'after-change-functions #'gpui--changed t)
  (dolist (timer (list gpui--timer gpui--edit-timer gpui--scroll-timer))
    (when timer (cancel-timer timer)))
  (when (process-live-p gpui--process)
    (set-process-sentinel gpui--process #'ignore)
    (ignore-errors (gpui--send :op "quit"))
    (run-at-time 1 nil (lambda (p) (when (process-live-p p) (delete-process p)))
                 gpui--process))
  (when (and (buffer-live-p gpui--preview) (not (eq gpui--preview (current-buffer))))
    (with-current-buffer gpui--preview (setq gpui--source nil))
    (when-let* ((win (get-buffer-window gpui--preview gpui--host)))
      (unless (one-window-p t (window-frame win)) (delete-window win)))
    (kill-buffer gpui--preview))
  (when gpui--cache
    (ignore-errors (delete-directory gpui--cache t))
    (setq gpui--cache nil gpui--remote-root nil))
  (setq gpui--process nil gpui--preview nil gpui--host nil gpui--timer nil gpui--pane nil
        gpui--geometry nil gpui--edit-timer nil gpui--last-start nil gpui--scroll-timer nil))

(defvar-local gpui--app-spec nil)
(defvar-local gpui--data-catalog nil)

(defun gpui--show-commit (directory revision)
  "Load the selected REVISION asynchronously in a read-only diff buffer."
  (let ((buffer (generate-new-buffer (format "*GPUI commit %s*" (substring revision 0 10)))))
    (with-current-buffer buffer
      (setq default-directory (file-name-as-directory directory))
      (diff-mode)
      (setq buffer-read-only t)
      (make-process
       :name "gpui-git-show" :file-handler t :buffer buffer :noquery t :connection-type 'pipe
       :command (list "git" "--no-pager" "show" "--no-color" "--no-ext-diff"
                      "--no-textconv" "--stat" "--patch" revision)
       :sentinel (lambda (proc _event)
                   (when (and (buffer-live-p buffer) (not (process-live-p proc)))
                     (with-current-buffer buffer
                       (goto-char (point-min))
                       (unless (zerop (process-exit-status proc))
                         (message "Git show failed, see %s" (buffer-name))))))))
    (pop-to-buffer buffer)))

(defun gpui--git-visit (root payload)
  "Visit a Git location relative to ROOT, preserving its TRAMP prefix."
  (let* ((location (json-parse-string payload :object-type 'plist :false-object nil))
         (path (plist-get location :path))
         (line (plist-get location :line))
         (blob (plist-get location :blob))
         (expected (plist-get location :expected))
         (default-directory root))
    (unless (and (stringp path) (not (string-empty-p path))
                 (not (string-prefix-p "/" path))
                 (not (member ".." (split-string path "/")))
                 (integerp line) (> line 0))
      (user-error "Invalid Git location"))
    (let* ((file (concat root path))
           (snapshot (and (stringp blob) (memq (length blob) '(40 64))
                          (string-match-p "\\`[a-f0-9]+\\'" blob)
                          (not (string-match-p "\\`0+\\'" blob))))
           (live (and (not (plist-get location :old)) (file-regular-p file)
                      (file-in-directory-p file root)
                      (find-file-noselect file))))
      (if (and live
               (or (not snapshot) (not (stringp expected))
                   (with-current-buffer live
                     (save-restriction
                       (widen)
                       (save-excursion
                         (goto-char (point-min))
                         (and (zerop (forward-line (1- line)))
                              (equal expected (buffer-substring-no-properties
                                               (point) (line-end-position)))))))))
          (pop-to-buffer live)
        (unless snapshot
          (user-error "No regular file or Git blob for %s" path))
        (let ((buffer (generate-new-buffer (format "*Git %s %s*" (substring blob 0 10) path))))
          (with-current-buffer buffer
            (setq default-directory root)
            (unless (zerop (process-file "git" nil t nil "cat-file" "blob" blob))
              (kill-buffer buffer)
              (user-error "Cannot read Git blob for %s" path))
            (setq buffer-read-only t)
            (set-buffer-modified-p nil)
            (view-mode 1))
          (pop-to-buffer buffer)))
      (widen)
      (goto-char (point-min))
      (forward-line (1- line))
      (recenter))))

(defun gpui--app-event (source proc action value)
  "Handle a renderer ACTION with VALUE only for the originating PROC and SOURCE."
  (when (buffer-live-p source)
    (with-current-buffer source
      (when (and (eq proc gpui--process) gpui--app-spec (stringp value))
        (let ((kind (car gpui--app-spec))
              (opts (cdr gpui--app-spec)))
          (cond
           ((and (equal action "catalog") (memq kind '(data postgres mysql)))
            (setq gpui--data-catalog (json-parse-string value :array-type 'list)))
           ((equal action "copy")
            (kill-new value)
            (message "GPUI copied %d characters" (length value)))
           ((and (eq kind 'git) (equal action "visit"))
            (gpui--git-visit (plist-get opts :file) value))
           ((and (eq kind 'git) (equal action "commit")
                 (memq (length value) '(40 64))
                 (string-match-p "\\`[0-9a-f]+\\'" value))
            (gpui--show-commit (plist-get opts :file) value))))))))

(defun gpui--receive (source proc chunk)
  "Collect complete protocol lines for SOURCE, including split or batched events."
  (let ((lines (split-string (concat (process-get proc 'partial) chunk) "\n" nil)))
    (process-put proc 'partial (car (last lines)))
    (dolist (line (butlast lines))
      (cond
       ((string-match "\\`ready \\([0-9]+\\)\\'" line)
        (process-put proc 'xid (string-to-number (match-string 1 line))))
       ((string-prefix-p "event " line)
        (when-let* ((event (ignore-errors (json-parse-string (substring line 6) :object-type 'plist)))
                    (action (plist-get event :action))
                    (value (plist-get event :value)))
          (pcase action
            ("loaded" (process-put proc 'loaded t) (process-put proc 'error nil))
            ("error" (process-put proc 'error value))
            (_ (run-at-time 0 nil #'gpui--app-event source proc action value)))))))))

(defun gpui--start (format-name &optional standalone args)
  (unless (eq window-system 'x)
    (user-error "GPUI preview requires graphical X11 Emacs"))
  (when (and (not standalone) (file-remote-p default-directory))
    (setq gpui--remote-root (file-name-as-directory (file-truename default-directory))
          gpui--cache (file-name-as-directory (make-temp-file "emacs-gpui-" t))
          format-name (concat "tramp-" format-name)))
  (let ((source (current-buffer))
        (program (let ((default-directory gpui--root)) (gpui--executable)))
        (process-environment (copy-sequence process-environment)))
    (setenv "WAYLAND_DISPLAY" nil)
    (when (getenv "SNAP") (setenv "GIO_MODULE_DIR" nil) (setenv "GIO_EXTRA_MODULES" nil) (setenv "GTK_PATH" nil))
    (setenv "DISPLAY" (or (frame-parameter nil 'display) (getenv "DISPLAY")))
    (setq gpui--host (selected-frame))
    (if standalone
        (setq gpui--preview source)
      (setq gpui--preview (generate-new-buffer (format "*GPUI: %s*" (buffer-name))))
      (with-current-buffer gpui--preview
        (gpui-preview-mode)
        (setq gpui--source source))
      (set-window-buffer (split-window-right) gpui--preview))
    (setq gpui--process
          (let ((default-directory (or gpui--cache default-directory)))
            (make-process
           :name "emacs-gpui" :connection-type 'pipe :noquery t :coding 'utf-8-unix
           :command (append (list program (concat "--format=" format-name))
                            args (when gpui-remote-images '("--remote-images")))
           :stderr (get-buffer-create "*GPUI log*")
           :filter (lambda (p chunk) (gpui--receive source p chunk))
           :sentinel (lambda (proc event)
                       (when (and (not (process-live-p proc)) (buffer-live-p source))
                         (with-current-buffer source
                           (when (eq proc gpui--process)
                             (gpui--disable)
                             (message "GPUI %s. See *GPUI log*" (string-trim event)))))))))
    (add-hook 'kill-buffer-hook #'gpui--stop nil t)
    (add-hook 'change-major-mode-hook #'gpui--stop nil t)
    (gpui--sync source)
    (unless standalone
      (add-hook 'after-change-functions #'gpui--changed nil t)
      (gpui--document source))
    (setq gpui--timer (run-at-time 0.1 0.1 #'gpui--sync source))))


(defun gpui--disable ()
  (cond ((eq gpui--active-mode 'gpui-app-mode) (kill-buffer (current-buffer)))
        (gpui--active-mode (funcall gpui--active-mode -1))))

(defun gpui--toggle (mode format-name)
  "Manage the single preview session belonging to the source buffer."
  (cond
   ((not (symbol-value mode))
    (when (eq gpui--active-mode mode)
      (setq gpui--active-mode nil)
      (gpui--stop)))
   ((not (and (eq gpui--active-mode mode) (process-live-p gpui--process)))
    (gpui--disable)
    (setq gpui--active-mode mode)
    (condition-case err (gpui--start format-name)
      (error (gpui--disable)
             (signal (car err) (cdr err)))))))

;;;###autoload
(define-minor-mode gpui-markdown-preview-mode
  "Toggle an embedded X11 Markdown preview."
  :lighter " GPUI-MD"
  (gpui--toggle 'gpui-markdown-preview-mode "markdown"))

;;;###autoload
(define-minor-mode gpui-html-preview-mode
  "Toggle a WebKit preview.  Trusted HTML only, scripts run on every reload."
  :lighter " GPUI-HTML"
  (gpui--toggle 'gpui-html-preview-mode "html"))

;;;###autoload
(defun gpui-preview ()
  "Toggle the appropriate preview for this document."
  (interactive)
  (cond (gpui--active-mode (gpui--disable))
        ((or (derived-mode-p 'html-mode 'mhtml-mode 'html-ts-mode)
             (member (downcase (or (file-name-extension (or buffer-file-name (buffer-name))) ""))
                     '("html" "htm" "xhtml")))
         (gpui-html-preview-mode 1))
        (t (gpui-markdown-preview-mode 1))))


(define-derived-mode gpui-app-mode special-mode "GPUI App"
  "Independent GPUI application.  Use g to restart and q to close."
  (setq-local cursor-type nil
              gpui-follow-scroll nil))

(defun gpui-app-filter (text)
  "Filter visible rows by TEXT, ignoring case.  Empty input clears the filter."
  (interactive "sFilter: ")
  (gpui--send :op "filter" :text text))

(defun gpui-app-reload ()
  "Restart this application and refresh remote snapshots."
  (interactive)
  (gpui--stop)
  (condition-case err
      (apply #'gpui--launch-app gpui--app-spec)
    (error (gpui--stop) (signal (car err) (cdr err)))))

(keymap-set gpui-app-mode-map "q" #'kill-current-buffer)
(keymap-set gpui-app-mode-map "g" #'gpui-app-reload)
(keymap-set gpui-app-mode-map "/" #'gpui-app-filter)
(dolist (binding '(("<up>" . "up") ("<down>" . "down")
                   ("<left>" . "left") ("<right>" . "right")
                   ("<prior>" . "prev") ("<next>" . "next")
                   ("<home>" . "home") ("<end>" . "end")
                   ("+" . "in") ("=" . "in") ("-" . "out") ("0" . "reset")
                   ("RET" . "open") ("TAB" . "tab")
                   ("d" . "diff") ("D" . "emacs_diff")
                   ("c" . "copy") ("v" . "value") ("b" . "back")
                   ("p" . "stop") ("f" . "follow") ("s" . "sort")))
  (let ((action (cdr binding)))
    (keymap-set gpui-app-mode-map (car binding)
                (lambda () (interactive) (gpui--send :op "navigate" :key action)))))

(defvar gpui--git-map
  (let ((map (make-sparse-keymap)))
    (set-keymap-parent map gpui-app-mode-map)
    (dolist (key '("1" "2" "3" "4" "M-1" "M-2" "M-3" "M-4"))
      (let ((action key))
        (keymap-set map key
                    (lambda () (interactive) (gpui--send :op "navigate" :key action)))))
    map)
  "Navigation and section levels for Git buffers.")

(dolist (binding '(("n" . "<down>") ("p" . "<up>")
                   ("b" . "b") ("u" . "b")))
  (keymap-set gpui--git-map (car binding) (keymap-lookup gpui-app-mode-map (cdr binding))))

(keymap-set gpui--git-map "f"
            (lambda () (interactive) (gpui--send :op "navigate" :key "forward")))

(defun gpui--ssh-host (path)
  "Translate a simple SSH TRAMP PATH to an OpenSSH destination."
  (when (file-remote-p path)
    (let ((user (file-remote-p path 'user))
          (host (file-remote-p path 'host)))
      (unless (and (member (file-remote-p path 'method) '("ssh" "scp" "sshx"))
                   (not (string-match-p "[|#]" (file-remote-p path))))
        (user-error "Use a single SSH host alias with Port or ProxyJump in ~/.ssh/config"))
      (concat (when user (concat user "@")) host))))

(defun gpui--launch-app (kind &rest opts)
  (let* ((path (plist-get opts :file))
         (file path)
         (text (plist-get opts :text))
         (host (unless (plist-get opts :request) (plist-get opts :host)))
         (process-environment (copy-sequence process-environment)))
    (when (plist-get opts :request)
      (let ((bin (expand-file-name "target/gpui-data/bin" gpui--root)))
        (when (file-executable-p (expand-file-name "python3" bin))
          (setenv "PATH" (concat bin path-separator (getenv "PATH"))))))
    (when (and path (file-remote-p path))
      (if (eq kind 'git)
          (setq file (file-remote-p path 'localname))
        (setq gpui--cache (file-name-as-directory (make-temp-file "gpui-app-" t))
              file (expand-file-name (file-name-nondirectory path) gpui--cache))
        (copy-file path file)))
    (gpui--start
     (symbol-name kind) t
     (append (when file (list (concat "--path=" file)))
             (when host (list (concat "--host=" host)))
             (when (plist-get opts :table) (list (concat "--table=" (plist-get opts :table))))
             (when text '("--input"))))
    (when (plist-get opts :request)
      (gpui--send :op "connect" :request (plist-get opts :request)))
    (when text (gpui--send :op "document" :text text))))

(defun gpui-open (kind &rest options)
  "Open KIND in its own buffer with OPTIONS.
Supported keywords include :file, :host, :text, :table and :request."
  (apply #'gpui--open-in nil kind options))

(defun gpui--open-in (reuse kind &rest options)
  (unless (memq kind '(jtop data postgres mysql mqtt image git json cbor))
    (user-error "Unknown GPUI app"))
  (let* ((file (plist-get options :file))
         (path (and file (expand-file-name file)))
         (host (pcase kind
                 ('git (and path (gpui--ssh-host path)))
                 ((or 'jtop 'postgres 'mysql 'mqtt) (plist-get options :host))))
         (text (plist-get options :text)))
    (when (and (memq kind '(postgres mysql mqtt)) (not (plist-get options :request)))
      (user-error "Use gpui-data-connect"))
    (unless (or (memq kind '(jtop data postgres mysql mqtt)) path (and (eq kind 'json) text))
      (user-error "Missing file"))
    (when (and path
               (not (if (eq kind 'git) (file-directory-p path) (file-regular-p path))))
      (user-error "Invalid GPUI path"))
    (when (eq kind 'git)
      (setq path (file-name-as-directory
                  (expand-file-name (or (locate-dominating-file path ".git") path)))))
    (when path (setq options (plist-put options :file path)))
    (when host (setq options (plist-put options :host host)))
    (let* ((name (format "*GPUI %s: %s*" kind
                         (if path (file-name-nondirectory (directory-file-name path))
                           (or host "local"))))
           (buffer (if reuse (current-buffer) (generate-new-buffer name)))
           (previous gpui--app-spec))
      (unless reuse
        (switch-to-buffer buffer)
        (gpui-app-mode))
      (setq default-directory gpui--root
            gpui--active-mode 'gpui-app-mode
            gpui--app-spec (cons kind options))
      (condition-case err
          (gpui-app-reload)
        (error
         (if reuse
             (progn (setq gpui--app-spec previous) (gpui-app-reload))
           (kill-buffer buffer))
         (signal (car err) (cdr err))))
      (when reuse (rename-buffer name t))
      (when (eq kind 'git) (use-local-map gpui--git-map))
      (when (memq kind '(data postgres mysql mqtt))
        (use-local-map (gpui--data-map kind))
        (gpui--data-init-tabs))
      buffer)))

;;;###autoload
(defun gpui-jtop (&optional host)
  "Monitor local Linux or HOST.  With prefix, prompt for an SSH destination."
  (interactive (list (if current-prefix-arg
                         (let ((s (read-string "SSH destination (empty for local): ")))
                           (unless (string-empty-p s) s))
                       (gpui--ssh-host default-directory))))
  (gpui-open 'jtop :host host))

(defun gpui-data-table ()
  "Choose a table from the current database without switching source tabs."
  (interactive)
  (unless gpui--data-catalog (user-error "No tables available yet"))
  (let* ((choices (mapcar (lambda (pair)
                            (pcase-let ((`(,schema ,table) pair))
                              (cons (if (string-empty-p schema) table
                                      (format "%s.%s" schema table)) pair)))
                          gpui--data-catalog))
         (name (completing-read "Table: " choices nil t))
         (pair (cdr (assoc name choices)))
         (opts (cdr gpui--app-spec))
         (request (plist-get opts :request)))
    (unless pair (user-error "Choose a table"))
    (if request
        (progn
          (setq request (plist-put request :schema (car pair))
                request (plist-put request :action "preview")
                request (plist-put request :value (cadr pair)))
          (setcdr gpui--app-spec (plist-put opts :request request)))
      (setcdr gpui--app-spec (plist-put opts :table (cadr pair))))
    (gpui-app-reload)))

(defun gpui--data-action (action)
  "Run a query or change the current MQTT subscription."
  (let* ((request (copy-sequence (plist-get (cdr gpui--app-spec) :request)))
         (text (if (equal action "query") (read-string "SQL: " "SELECT " t)
                 (read-string "Topic filter: "))))
    (setq request (plist-put request :action action)
          request (plist-put request :value text))
    (setcdr gpui--app-spec (plist-put (cdr gpui--app-spec) :request request))
    (gpui-app-reload)))

(defun gpui--data-map (kind)
  (let ((map (make-sparse-keymap)))
    (set-keymap-parent map gpui-app-mode-map)
    (keymap-set map "+" #'gpui-data-add)
    (keymap-set map "q" #'gpui-data-close)
    (keymap-set map "<backtab>" (lambda () (interactive) (gpui-data-switch t)))
    (keymap-set map "TAB" #'gpui-data-switch)
    (keymap-set map "<tab>" #'gpui-data-switch)
    (let* ((file (plist-get (cdr gpui--app-spec) :file))
           (ext (downcase (or (and file (file-name-extension file)) ""))))
      (when (or (memq kind '(postgres mysql)) (member ext '("sqlite" "sqlite3" "db")))
        (keymap-set map "t" #'gpui-data-table)
        (keymap-set map "RET" #'gpui-data-table))
      (unless (or (eq kind 'mqtt) (member ext '("json" "cbor")))
        (keymap-set map "d" (lambda () (interactive) (gpui--send :op "navigate" :key "columns"))))
      (when (memq kind '(postgres mysql mqtt))
        (keymap-set map "i" (lambda () (interactive)
                              (gpui--data-action (if (eq kind 'mqtt) "topic" "query"))))))
    map))

(defun gpui--data-decode (value)
  (when value
    (decode-coding-string (url-unhex-string value) 'utf-8)))

(defun gpui--data-url (input &optional use-default-tls)
  "Parse a connection URL without retaining its raw credentials."
  (let* ((url (url-generic-parse-url input))
         (scheme (url-type url))
         (kind (pcase scheme
                 ((or "postgres" "postgresql" "psql") 'postgres)
                 ("mysql" 'mysql)
                 ((or "mqtt" "mqtts") 'mqtt)
                 (_ (user-error "Expected postgres://, mysql://, mqtt:// or mqtts://"))))
         (host (or (url-host url) ""))
         (port (url-portspec url))
         (parts (split-string (url-filename url) "[?]"))
         (target (url-target url))
         (path (string-remove-prefix "/" (car parts)))
         (tls (cond ((eq kind 'mqtt)
                     (when (cdr parts) (user-error "Unexpected MQTT URL parameter"))
                     (equal scheme "mqtts"))
                    ((not (cdr parts)) (or use-default-tls (y-or-n-p "Use verified TLS? ")))
                    ((equal (cdr parts) '("sslmode=verify-full")) t)
                    ((equal (cdr parts) '("sslmode=disable")) nil)
                    (t (user-error "Use sslmode=verify-full or sslmode=disable")))))
    (unless (and (or (string-match-p "\\`[[:alnum:]_.-]+\\'" host)
                     (string-match-p "\\`\\[[[:xdigit:].:]+\\]\\'" host))
                 (or (not port) (<= 1 port 65535)))
      (user-error "Invalid host or port"))
    (when (and target (not (and (eq kind 'mqtt) (string-empty-p target))))
      (user-error "Encode # as %%23 in the URL"))
    (list :kind kind :host (string-trim host "\\[" "\\]") :port port
          :tls tls :user (gpui--data-decode (url-user url))
          :password (gpui--data-decode (url-password url))
          :path (unless (and (string-empty-p path) (not target))
                  (concat (gpui--data-decode path) (when target "#"))))))

(defun gpui--data-connect (kind &optional parsed)
  (let* ((mqtt (eq kind 'mqtt))
         (host (or (plist-get parsed :host) (read-string "Host: " nil nil "localhost")))
         (tls (if parsed (plist-get parsed :tls) (y-or-n-p "Use verified TLS? ")))
         (default (gpui--data-port (if (eq kind 'postgres) 'psql kind) tls))
         (port (if parsed (or (plist-get parsed :port) default) (read-number "Port: " default)))
         (path (plist-get parsed :path))
         (database (unless mqtt (or path (read-string "Database: "))))
         (user (or (plist-get parsed :user)
                   (if (and parsed mqtt) ""
                     (read-string (if mqtt "User (empty for anonymous): " "User: ")))))
         (password (or (plist-get parsed :password)
                       (if (and mqtt (string-empty-p user)) "" (read-passwd "Password: "))))
         (topic (when mqtt (or path (read-string "Topic filter: ")))))
    (unless (and (integerp port) (<= 1 port 65535)) (user-error "Invalid port"))
    (list kind :host host
               :request (list :host host :port port :tls (if tls t :false)
                              :user user :password password :database database
                              :schema (if (eq kind 'postgres) "public" database)
                              :action (if mqtt "topic" "tables") :value (or topic "")))))

(defun gpui--data-spec (file table)
  (cond
   ((null file) '(data))
   ((memq file '(file sqlite))
    (list 'data :file (read-file-name "Data file: " nil nil t)
               :table (if (eq file 'sqlite) (read-string "SQLite table: ") table)))
   ((memq file '(postgres mysql mqtt)) (gpui--data-connect file))
   ((or (eq file 'url) (and (stringp file) (string-match-p "^[a-zA-Z]+://" file)))
    (let ((parsed (gpui--data-url (if (eq file 'url) (read-passwd "Connection URL: ") file))))
      (gpui--data-connect (plist-get parsed :kind) parsed)))
   (t (list 'data :file file :table table))))

(defvar-local gpui--data-group nil
  "Shared list of source buffers, with a sentinel at the front.")

(defun gpui--data-tabs ()
  (seq-filter (lambda (buffer)
                (and (buffer-live-p buffer)
                     (eq (buffer-local-value 'gpui--data-group buffer) gpui--data-group)))
              (cdr gpui--data-group)))

(defun gpui--data-tab-name (buffer &optional _tabs)
  (with-current-buffer buffer
    (let* ((kind (car gpui--app-spec))
           (opts (cdr gpui--app-spec))
           (request (plist-get opts :request)))
      (if request
          (format "%s %s/%s" kind (plist-get request :host)
                  (or (plist-get request :database) (plist-get request :value)))
        (if-let* ((file (plist-get opts :file)))
            (file-name-nondirectory file)
          "Data")))))

(defun gpui--data-init-tabs ()
  (unless gpui--data-group
    (setq gpui--data-group (list 'sources (current-buffer))))
  (setq-local tab-line-tabs-function #'gpui--data-tabs
              tab-line-tab-name-function #'gpui--data-tab-name
              tab-line-new-button-show t
              tab-line-new-tab-choice #'gpui-data-add
              tab-line-close-tab-function #'kill-buffer)
  (tab-line-mode 1))

(defun gpui--data-prompt ()
  (let ((source (intern (completing-read "New source (TAB for choices): "
                                         '("file" "sqlite" "postgres" "mysql" "mqtt" "url")
                                         nil t nil nil "file"))))
    (gpui--data-spec source nil)))

(defun gpui--data-port (scheme tls)
  (pcase scheme ('mqtt (if tls 8883 1883)) ('psql 5432) ('mysql 3306)))

(defun gpui--data-url-fields (text)
  "Convert a pasted connection URL to GPUI field values."
  (let* ((parsed (gpui--data-url (string-trim text) t))
         (kind (plist-get parsed :kind))
         (scheme (if (eq kind 'postgres) 'psql kind))
         (tls (plist-get parsed :tls)))
    (list :scheme (symbol-name scheme) :tls (if tls t :false)
          :host (plist-get parsed :host)
          :port (number-to-string (or (plist-get parsed :port) (gpui--data-port scheme tls)))
          :user (or (plist-get parsed :user) "")
          :password (or (plist-get parsed :password) "")
          :path (concat "/" (plist-get parsed :path)))))

(defun gpui--data-form-spec (fields)
  "Convert the GPUI dialog result into a data source."
  (if-let* ((file (plist-get fields :file)))
      (progn
        (unless (file-regular-p file) (user-error "Choose a data file"))
        (list 'data :file (expand-file-name file)))
    (let ((kind (pcase (plist-get fields :scheme)
                  ("mqtt" 'mqtt) ("psql" 'postgres) ("mysql" 'mysql)
                  (_ (user-error "Unsupported data source"))))
          (path (plist-get fields :path)))
      (setq fields (plist-put fields :tls (eq t (plist-get fields :tls))))
      (gpui--data-connect
       kind (plist-put fields :path
                       (if (and (eq kind 'mqtt) (member path '("" "/"))) "/"
                         (string-remove-prefix "/" path)))))))

(defun gpui--data-dialog-reply (action)
  (condition-case nil
      (pcase action
        ("Browse"
         (select-frame-set-input-focus (selected-frame))
         (list :file (read-file-name "Data file: " nil nil t)))
        ("Paste URL"
         (let ((text (gui-get-selection 'CLIPBOARD 'UTF8_STRING)))
           (unless (stringp text) (user-error "Empty clipboard"))
           (gpui--data-url-fields text))))
    (quit (list :error ""))
    (error (list :error "Check the file path or connection URL."))))

(defun gpui--data-dialog ()
  "Run the standalone GPUI form.  Exchange JSON through anonymous pipes."
  (if (not (display-graphic-p))
      (gpui--data-prompt)
    (let ((process-environment (copy-sequence process-environment))
          (default-directory gpui--root)
          (partial "") messages proc result)
      (setenv "WAYLAND_DISPLAY" nil)
      (setenv "DISPLAY" (or (frame-parameter nil 'display) (getenv "DISPLAY")))
      (unwind-protect
          (progn
            (setq proc
                  (make-process
                   :name "gpui-data-dialog" :connection-type 'pipe :noquery t
                   :coding 'utf-8-unix :stderr (get-buffer-create "*GPUI log*")
                   :command (list (gpui--executable) "--format=data-dialog")
                   :sentinel #'ignore
                   :filter (lambda (_ chunk)
                             (let ((lines (split-string (concat partial chunk) "\n")))
                               (setq partial (car (last lines))
                                     messages (append messages (butlast lines)))))))
            (while (and (not result) (or messages (process-live-p proc)))
              (if (not messages)
                  (accept-process-output proc 0.1)
                (let* ((fields (json-parse-string (pop messages) :object-type 'plist))
                       (action (plist-get fields :action)))
                  (if action
                      (process-send-string
                       proc (concat (json-serialize (gpui--data-dialog-reply action)) "\n"))
                    (setq result (gpui--data-form-spec fields))))))
            (cond (result result)
                  ((zerop (process-exit-status proc)) (keyboard-quit))
                  (t (user-error "GPUI dialog failed, see *GPUI log*"))))
        (when (process-live-p proc) (delete-process proc))))))

(defun gpui-data-add ()
  "Open a source in a new tab, reusing an empty initial viewer."
  (interactive)
  (unless gpui--data-group (user-error "Open gpui-data first"))
  (let* ((group gpui--data-group)
         (empty (equal gpui--app-spec '(data)))
         (spec (gpui--data-dialog))
         (buffer (apply #'gpui--open-in empty spec)))
    (unless empty
      (setq gpui--data-group group)
      (setcdr group (append (gpui--data-tabs) (list buffer))))
    (force-mode-line-update t)
    buffer))

(defun gpui-data-switch (&optional reverse)
  "Cycle through existing data sources, backwards with REVERSE."
  (interactive)
  (let ((tabs (gpui--data-tabs)))
    (cond
     ((null tabs) (user-error "Open gpui-data first"))
     ((null (cdr tabs)) (message "Press + to add a source"))
     (t (switch-to-buffer
         (nth (mod (+ (cl-position (current-buffer) tabs) (if reverse -1 1))
                   (length tabs)) tabs))))))

(defun gpui-data-close ()
  "Close the current source and return to another tab if available."
  (interactive)
  (let ((old (current-buffer)))
    (when (cdr (gpui--data-tabs)) (gpui-data-switch))
    (kill-buffer old)))

;;;###autoload
(defun gpui-data (&optional file table)
  "Open a data viewer, then press + to add a source and TAB to cycle.
With a prefix, choose an SQLite FILE and TABLE directly.
FILE may also be a PostgreSQL, MySQL or MQTT URL or a source symbol."
  (interactive (list (when current-prefix-arg 'sqlite)))
  (apply #'gpui-open (gpui--data-spec file table)))

;;;###autoload
(defalias 'gpui-data-connect #'gpui-data)

;;;###autoload
(defun gpui-image (file)
  "Open a local or TRAMP image FILE."
  (interactive "fImage: ")
  (gpui-open 'image :file file))


;;;###autoload
(defun gpui-git (&optional directory)
  "Browse local or SSH TRAMP Git history and diffs at DIRECTORY.
With a prefix, choose a directory.  Use d for working tree changes."
  (interactive)
  (gpui-open 'git :file (or directory
                            (and (not current-prefix-arg)
                                 (locate-dominating-file default-directory ".git"))
                            (read-directory-name "Git repository: " nil nil t))))

(defun gpui--region-text ()
  (when (use-region-p)
    (buffer-substring-no-properties (region-beginning) (region-end))))

;;;###autoload
(defun gpui-json-buffer ()
  "Inspect a JSON snapshot of the active region or current buffer."
  (interactive)
  (gpui-open 'json :text (or (gpui--region-text)
                             (buffer-substring-no-properties (point-min) (point-max)))))

(declare-function dired-get-file-for-visit "dired")

(defun gpui--read-data-file (format-name)
  (if (derived-mode-p 'dired-mode)
      (dired-get-file-for-visit)
    (read-file-name (format "%s file: " format-name) default-directory nil t)))

;;;###autoload
(defun gpui-json (&optional file)
  "Inspect JSON in FILE.  Use the file at point in Dired, otherwise prompt."
  (interactive)
  (gpui-open 'json :file (or file (gpui--read-data-file "JSON"))))

;;;###autoload
(defun gpui-cbor (&optional file)
  "Inspect CBOR in FILE.  Use the file at point in Dired, otherwise prompt."
  (interactive)
  (gpui-open 'cbor :file (or file (gpui--read-data-file "CBOR"))))

(provide 'emacs-gpui)
;;; emacs-gpui.el ends here
