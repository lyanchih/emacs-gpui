;;; -*- lexical-binding: t; -*-
(require 'tramp)
(add-to-list 'tramp-methods
 '("egtest" (tramp-login-program "sh") (tramp-login-args (("-i")))
   (tramp-remote-shell "/bin/sh") (tramp-remote-shell-args ("-c"))))
(setq tramp-verbose 1)
(setenv "GPUI_TEST_PREFIX" "/egtest:localhost:")
