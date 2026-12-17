;;; emacs-gpui.el --- Native X11 document preview -*- lexical-binding: t; -*-

;; Package-Requires: ((emacs "29.1"))

;;; Commentary:
;; M-x gpui-preview opens a live GPUI pane to the right.

;;; Code:
(require 'cl-lib)
(require 'json)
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

(defun gpui--document (source)
  (when (buffer-live-p source)
    (with-current-buffer source
      (setq gpui--edit-timer nil)
      (save-restriction
        (widen)
        (gpui--send :op "document" :text
                    (buffer-substring-no-properties (point-min) (point-max)))))))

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
  (when (buffer-live-p gpui--preview)
    (with-current-buffer gpui--preview (setq gpui--source nil))
    (when-let* ((win (get-buffer-window gpui--preview gpui--host)))
      (unless (one-window-p t (window-frame win)) (delete-window win)))
    (kill-buffer gpui--preview))
  (setq gpui--process nil gpui--preview nil gpui--host nil gpui--timer nil gpui--pane nil
        gpui--geometry nil gpui--edit-timer nil gpui--last-start nil gpui--scroll-timer nil))

(defun gpui--start (format-name)
  (unless (eq window-system 'x)
    (user-error "GPUI preview requires graphical X11 Emacs"))
  (when (file-remote-p default-directory)
    (user-error "GPUI preview requires a local directory"))
  (let ((source (current-buffer))
        (program (gpui--executable))
        (process-environment (copy-sequence process-environment)))
    (setenv "WAYLAND_DISPLAY" nil)
    (when (getenv "SNAP") (setenv "GIO_MODULE_DIR" nil) (setenv "GIO_EXTRA_MODULES" nil) (setenv "GTK_PATH" nil))
    (setenv "DISPLAY" (or (frame-parameter nil 'display) (getenv "DISPLAY")))
    (setq gpui--host (selected-frame)
          gpui--preview (generate-new-buffer (format "*GPUI: %s*" (buffer-name))))
    (with-current-buffer gpui--preview
      (gpui-preview-mode)
      (setq gpui--source source))
    (set-window-buffer (split-window-right) gpui--preview)
    (setq gpui--process
          (make-process
           :name "emacs-gpui" :connection-type 'pipe :noquery t :coding 'utf-8-unix
           :command (append (list program (concat "--format=" format-name))
                            (when gpui-remote-images '("--remote-images")))
           :stderr (get-buffer-create "*GPUI log*")
           :filter (lambda (p chunk)
                     (let ((s (concat (process-get p 'partial) chunk)))
                       (if (string-match "ready \\([0-9]+\\)\n" s)
                           (process-put p 'xid (string-to-number (match-string 1 s)))
                         (process-put p 'partial s))))
           :sentinel (lambda (proc event)
                       (when (and (not (process-live-p proc)) (buffer-live-p source))
                         (with-current-buffer source
                           (when (eq proc gpui--process)
                             (gpui--disable)
                             (message "GPUI %s. See *GPUI log*" (string-trim event))))))))
    (add-hook 'kill-buffer-hook #'gpui--stop nil t)
    (add-hook 'change-major-mode-hook #'gpui--stop nil t)
    (add-hook 'after-change-functions #'gpui--changed nil t)
    (gpui--sync source)
    (gpui--document source)
    (setq gpui--timer (run-at-time 0.1 0.1 #'gpui--sync source))))


(defun gpui--disable ()
  (when gpui--active-mode (funcall gpui--active-mode -1)))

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

(provide 'emacs-gpui)
;;; emacs-gpui.el ends here
