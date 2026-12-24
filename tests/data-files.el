;;; data-files.el --- File selection tests -*- lexical-binding: t; -*-
(require 'ert)
(require 'dired)
(require 'emacs-gpui)

(ert-deftest gpui-data-file-at-point ()
  (let* ((file (expand-file-name "Cargo.toml" gpui--root))
         (buffer (dired-noselect gpui--root)))
    (unwind-protect
        (with-current-buffer buffer
          (should (dired-goto-file file))
          (cl-letf (((symbol-function 'gpui-open) #'list))
            (should (equal (call-interactively #'gpui-json) (list 'json :file file)))
            (should (equal (call-interactively #'gpui-cbor) (list 'cbor :file file)))))
      (kill-buffer buffer))))

(ert-deftest gpui-data-file-prompt ()
  (with-temp-buffer
    (setq default-directory temporary-file-directory
          buffer-file-name "example.json")
    (cl-letf (((symbol-function 'gpui-open) #'list)
              ((symbol-function 'read-file-name)
               (lambda (_prompt dir _default mustmatch)
                 (should (equal dir temporary-file-directory))
                 (should mustmatch)
                 "selected")))
      (should (equal (call-interactively #'gpui-json) '(json :file "selected")))
      (should (equal (call-interactively #'gpui-cbor) '(cbor :file "selected"))))))
