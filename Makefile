EMACS ?= emacs
GUI = $(EMACS) -Q -L lisp -l lisp/emacs-gpui.el

.PHONY: build demo demo-html test check
build:
	cargo build --locked

demo: build
	$(GUI) --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' examples/demo.md --eval '(gpui-markdown-preview-mode 1)'

demo-html: build
	$(GUI) --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' examples/demo.html --eval '(gpui-preview)'

check:
	cargo fmt --check
	cargo clippy --locked --no-deps -- -D warnings
	$(EMACS) -Q --batch -L lisp --eval '(setq byte-compile-error-on-warn t)' -f batch-byte-compile lisp/emacs-gpui.el

test: build check
	timeout 60 $(GUI) -geometry 112x34 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/x11.el

.PHONY: test-tramp
test-tramp: build check
	timeout 60 $(GUI) -geometry 112x34 --eval '(setq gpui-program (expand-file-name "target/debug/emacs-gpui"))' -l tests/tramp.el -l tests/x11.el
