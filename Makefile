APP=./bin/amm.app

all: open

build: clean
	mkdir -p -v $(APP)/Contents/Resources
	mkdir -p -v $(APP)/Contents/MacOS
	cp ./appInfo/Info.plist $(APP)/Contents/Info.plist
	cp ./assets/icon.icns $(APP)/Contents/Resources/icon.icns
	cargo build --release
	cp ./target/release/amm $(APP)/Contents/MacOS/amm
	codesign --force --deep --sign - $(APP)

open: build
	open ./bin

clean:
	rm -rf ./bin

start:
	cargo run

test:
	cargo test

vet:
	cargo clippy --all-targets -- -D warnings

fmt:
	cargo fmt

.PHONY: all build open clean start test vet fmt
