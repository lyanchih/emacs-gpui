EMACS ?= emacs
GUI = $(EMACS) -Q -L lisp -l lisp/emacs-gpui.el

.PHONY: build demo demo-html demo-google test check
build:
	cargo build --locked

demo: build
	$(GUI) --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' examples/demo.md --eval '(gpui-markdown-preview-mode 1)'

demo-html: build
	$(GUI) --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' examples/demo.html --eval '(gpui-preview)'

demo-google: build
	$(GUI) --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' --eval '(gpui-google)'

check:
	cargo fmt --check
	cargo clippy --locked --no-deps -- -D warnings
	$(EMACS) -Q --batch -L lisp --eval '(setq byte-compile-error-on-warn t)' -f batch-byte-compile lisp/emacs-gpui.el
	$(EMACS) -Q --batch -L lisp -l tests/data-files.el -l tests/google.el -f ert-run-tests-batch-and-exit

test: build check
	timeout 60 $(GUI) -geometry 112x34 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/x11.el

.PHONY: test-tramp
test-tramp: build check
	timeout 60 $(GUI) -geometry 112x34 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/tramp.el -l tests/x11.el

.PHONY: test-apps
test-apps: build check
	timeout 75 $(GUI) -geometry 90x30 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/tramp.el -l tests/apps.el

.PHONY: test-inspect
test-inspect: build check
	timeout 100 $(GUI) -geometry 110x36 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/inspect.el

.PHONY: test-git
test-git: build check
	timeout 75 $(GUI) -geometry 110x36 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/tramp.el -l tests/git.el
