;;; apps.el --- Standalone tools X11 integration test -*- lexical-binding: t; -*-
(require 'emacs-gpui)
(require 'cl-lib)
(defun apps-check (ok name)
  (unless ok (error "%s" name))
  (write-region (concat "PASS  " name "\n") nil "/dev/stderr" t 'silent))

(defun apps-pixels (id)
  (with-temp-buffer
    (set-buffer-multibyte nil)
    (unless (zerop (call-process "xwd" nil t nil "-silent" "-id" id))
      (error "No X11 app window"))
    (buffer-string)))

(defun apps-test (kind path action &optional host)
  (let* ((app (gpui-open kind :file path :host host))
         (proc gpui--process)
         (cache gpui--cache)
         (deadline (+ 8 (float-time))))
    (while (and (< (float-time) deadline) (process-live-p proc)
                (not (process-get proc 'xid)))
      (sit-for 0.1))
    (let ((id (number-to-string (or (process-get proc 'xid) (error "No XID")))))
      (sit-for 1.2)
      (let ((before (apps-pixels id)))
        (when (getenv "GPUI_TEST_SHOTS")
          (call-process "xwd" nil nil nil "-silent" "-id" id "-out"
                        (expand-file-name (format "%s.xwd" kind) (getenv "GPUI_TEST_SHOTS"))))
        (apps-check (and (eq gpui--preview app) (string-match-p (unibyte-string 41 26 16) before))
                    (format "%s embedded" kind))
        (when (eq kind 'image)
          (apps-check (string-match-p (unibyte-string 56 37 21) before) "SVG visible"))
        (when (eq kind 'data)
          (call-interactively (lookup-key gpui-app-mode-map "s"))
          (sit-for 0.4)
          (apps-check (not (equal before (apps-pixels id))) "Sorted table"))
        (funcall action)
        (sit-for 1.8)
        (apps-check (not (equal before (apps-pixels id))) (format "%s live update" kind))))
    (when (eq kind 'image)
      (gpui-app-reload)
      (sit-for 1.5)
      (apps-check (and (not (process-live-p proc)) (process-live-p gpui--process)
                       (process-get gpui--process 'xid)) "Image reloaded")
      (setq proc gpui--process))
    (kill-buffer app)
    (sit-for 1.1)
    (apps-check (and (not (process-live-p proc)) (or (not cache) (not (file-exists-p cache))))
                (format "%s stopped" kind))))

(defun apps-test-ssh ()
  "Stand in for ssh locally, including its remote shell argument joining."
  (let* ((dir (make-temp-file "gpui-test-ssh-" t))
         (stub (expand-file-name "ssh" dir))
         (process-environment (copy-sequence process-environment))
         (host (gpui--ssh-host "/ssh:test@fixture:/tmp/")))
    (unwind-protect
        (progn
          (apps-check (equal host "test@fixture") "SSH TRAMP destination")
          (write-region
           "#!/bin/sh
while [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done
[ \"$2\" = test@fixture ] || exit 1
shift 2
exec sh -c \"exec $*\"
" nil stub nil 'silent)
          (set-file-modes stub #o700)
          (setenv "PATH" (concat dir ":" (getenv "PATH")))
          (apps-test 'jtop nil #'ignore host))
      (delete-directory dir t))))

(defun apps-run ()
  (let ((prefix (or (getenv "GPUI_TEST_PREFIX") "")))
    (let ((csv (make-temp-file "apps-" nil ".csv")))
      (unwind-protect
          (progn
            (write-region "name,score\nzoe,19\nbob,8\ncarol,23\n" nil csv nil 'silent)
            (apps-test 'data (concat prefix csv) (lambda () (gpui-app-filter "bob"))))
        (delete-file csv)))
    (apps-test 'image (concat prefix (expand-file-name "examples/orbit.svg" gpui--root))
               (lambda () (gpui--send :op "navigate" :key "out")))
    (apps-test 'jtop nil #'ignore)
    (apps-test-ssh)))

(run-at-time 0.3 nil
 (lambda ()
   (condition-case err
       (progn (apps-run) (kill-emacs 0))
     (error
      (write-region (format "ERROR %S\n%s" err
                            (if (get-buffer "*GPUI log*")
                                (with-current-buffer "*GPUI log*" (buffer-string)) ""))
                    nil "/dev/stderr" t 'silent)
      (kill-emacs 1)))))
