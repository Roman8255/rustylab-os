# Short names for the scripts in scripts/. Run `make help`.
.PHONY: help bundle-macos run demo build build-app build-agent build-web test test-docker test-capture start-agent stop-agent start-mock stop-mock status screenshot screenshots docker-test docker-shot docker-agent docker-openwrt openwrt-up package-router package-openwrt build-package test-package allow-speed-test virus-scan translate clean pi-router pi-router-confirm

help:
	@echo "make pi-router       make a Pi on a cable a router (SSID=name), then make pi-router-confirm"
	@echo "make run             window app"
	@echo "make demo            window app + pretend router (everything works without hardware)"
	@echo "make build           build window app and router agent"
	@echo "make build-web       window app for the browser (WebAssembly) -> dist/web"
	@echo "make test            all tests"
	@echo "make test-docker     all tests inside Docker"
	@echo "make test-capture    packet capture with a real tcpdump (Docker)"
	@echo "make start-agent     router agent web console in the background (http://127.0.0.1:4180)"
	@echo "make stop-agent      stop it"
	@echo "make start-mock      pretend OpenWrt router (port 8080)"
	@echo "make stop-mock       stop it"
	@echo "make status          what is running"
	@echo "make screenshot      save shots/now.png"
	@echo "make screenshots     the README pictures -> shots/readme/"
	@echo "make docker-openwrt   OpenWrt in Docker with the router agent inside (http://127.0.0.1:4180)"
	@echo "make openwrt-up       OpenWrt in Docker + window app connected to it"
	@echo "make bundle-macos    macOS app -> dist/ (SIGN_IDENTITY keeps the Keychain quiet)"
	@echo "make package-router  static agent for a router -> dist/rustylab-os (Docker)"
	@echo "make package-openwrt  OpenWrt packages (agent and browser console) for all routers -> dist/ (Docker)"
	@echo "make build-package   the same, with nothing to set: then scripts/deploy-router.sh root@..."
	@echo "make test-package    install, use and remove them on real OpenWrt systems (Docker)"
	@echo "make allow-speed-test HOST=root@192.168.1.1   let the speed test run on a router"
	@echo "make virus-scan      antivirus check of the source (ClamAV)"
	@echo "make translate       fill in missing texts in lang/ with Claude"
	@echo "make clean           stop everything and remove build output"

run:            ; @scripts/run.sh
demo:           ; @scripts/demo.sh
build:          ; @scripts/build.sh all
build-app:      ; @scripts/build.sh app
build-agent:    ; @scripts/build.sh agent
build-web:      ; @scripts/build-web.sh
test:           ; @scripts/test.sh
test-docker:    ; @scripts/test.sh --docker
test-capture:   ; @scripts/e2e-capture.sh
start-agent:    ; @scripts/start-agent.sh
stop-agent:     ; @scripts/stop-agent.sh
start-mock:     ; @scripts/start-mock-router.sh
stop-mock:      ; @scripts/stop-mock-router.sh
status:         ; @scripts/status.sh
screenshot:     ; @scripts/screenshot.sh
screenshots:    ; @scripts/screenshots.sh
docker-test:    ; @scripts/docker.sh test
docker-shot:    ; @scripts/docker.sh shot
docker-agent:   ; @scripts/docker.sh agent
docker-openwrt: ; @scripts/docker.sh openwrt
openwrt-up:     ; @scripts/openwrt-up.sh
bundle-macos:   ; @scripts/bundle-macos.sh
package-router: ; @scripts/package-router.sh
package-openwrt: ; @scripts/package-openwrt.sh all
build-package:  ; @scripts/build-package.sh
test-package:   ; @scripts/e2e-package.sh
allow-speed-test: ; @scripts/allow-speed-test.sh $(HOST)
virus-scan:     ; @scripts/virus-scan.sh
translate:      ; @scripts/translate.sh
clean:          ; @scripts/clean.sh

pi-router:
	scripts/pi-router.sh setup

pi-router-confirm:
	scripts/pi-router.sh confirm
