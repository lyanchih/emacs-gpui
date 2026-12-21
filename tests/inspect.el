;;; inspect.el --- Interactive tools integration tests -*- lexical-binding: t; -*-
(require 'emacs-gpui)
(require 'cl-lib)

(defun inspect-check (ok name)
  (unless ok (error "%s" name))
  (write-region (format "PASS  %s\n" name) nil "/dev/stderr" t 'silent))

(defun inspect-pixels ()
  (let ((id (number-to-string (process-get gpui--process 'xid)))
        (coding-system-for-read 'no-conversion))
    (with-temp-buffer
      (set-buffer-multibyte nil)
      (unless (zerop (call-process "xwd" nil t nil "-silent" "-id" id))
        (error "Missing GPUI window"))
      (buffer-string))))

(defun inspect-key (key)
  (call-interactively (keymap-lookup gpui-app-mode-map key))
  (sit-for 0.35))

(defun inspect-loaded ()
  (let ((end (+ (float-time) 12)))
    (while (and (process-live-p gpui--process)
                (not (process-get gpui--process 'error))
                (not (and (process-get gpui--process 'xid)
                          (process-get gpui--process 'loaded)))
                (< (float-time) end))
      (sit-for 0.08))
    (when-let* ((err (process-get gpui--process 'error))) (error "Renderer error %s" err))
    (unless (and (process-get gpui--process 'xid) (process-get gpui--process 'loaded))
      (error "Failed to load %s" (car gpui--app-spec)))
    (sit-for 0.55)))

(defun inspect-test (app key &optional extra)
  (let ((proc gpui--process)
        (kind (car gpui--app-spec)))
    (inspect-loaded)
    (let ((before (inspect-pixels)))
      (when (getenv "GPUI_TEST_SHOTS")
        (call-process "xwd" nil nil nil "-silent" "-id" (number-to-string (process-get proc 'xid))
                      "-out" (expand-file-name (format "%s.xwd" kind) (getenv "GPUI_TEST_SHOTS"))))
      (inspect-check (and (eq gpui--preview app) (string-match-p (unibyte-string 41 26 16) before))
                     (format "%s embedded" kind))
      (if key (inspect-key key) (sit-for 0.35))
      (inspect-check (not (equal before (inspect-pixels))) (format "%s changed" kind)))
    (when extra (funcall extra))
      (kill-buffer app)
      (sit-for 0.7)
      (inspect-check (not (process-live-p proc)) (format "%s closed" kind))))

(defun inspect-run ()
  (let ((select-enable-clipboard nil)
        (select-enable-primary nil)
        (kill-ring nil))
          (inspect-test (gpui-git gpui--root) "TAB"
                        (lambda ()
                          (inspect-key "TAB") (inspect-key "c")
                          (inspect-check (memq (length (car kill-ring)) '(40 64)) "Git SHA copied")
                          (save-window-excursion
                            (inspect-key "D")
                            (let ((diff (get-buffer (format "*GPUI commit %s*" (substring (car kill-ring) 0 10)))))
                              (inspect-check (and diff (with-current-buffer diff
                                                       (and (derived-mode-p 'diff-mode)
                                                            (string-match-p "commit " (buffer-string)))))
                                             "Git diff opened")
                              (kill-buffer diff)))))
          (inspect-test (gpui-open 'json :text "{\"a/b\": [1, 2], \"name\": \"GPUI\"}") "<down>"
                        (lambda ()
                          (inspect-key "c")
                          (inspect-check (equal (car kill-ring) "/a~1b") "Escaped JSON pointer")
                          (inspect-key "RET")
                          (gpui-app-filter "GPUI") (sit-for 0.15) (inspect-key "v")
                          (inspect-check (equal (car kill-ring) "GPUI") "Filter and copy JSON value")))))

(run-at-time 0.3 nil
 (lambda ()
   (condition-case err
       (progn (inspect-run) (kill-emacs 0))
     (error
      (write-region (format "ERROR %S\n%s" err
                            (if (get-buffer "*GPUI log*")
                                (with-current-buffer "*GPUI log*" (buffer-string)) ""))
                    nil "/dev/stderr" t 'silent)
      (kill-emacs 1)))))
