# The binaries tools/build-device-bins builds and tools/deploy-to-pi pushes. Source, do not run.
# Keep in step with the services in image/board/common/rootfs-overlay/etc/idealos/session.conf.
# shellcheck shell=sh disable=SC2034 # used by the scripts that source this
DEVICE_BINS="session busd dbd permd secretsd passwordsd ptyd netd btd sysmond backupd importd import-reader pdfd pdf-worker printd page-worker videod audiod maild html-worker jellyfind feedd feed-worker weatherd zimd zim-worker weblited weblite-worker speechd synthd schedd spelld remoted remote-helper computersd chatd-imessage chatd-matrix modeld ocr-worker llm-worker sociald net-fetch osctl compositor kms-probe share-probe decode-probe app-host"
# Built natively in the VM by tools/build-browser-host, not by Buildroot (Servo).
NATIVE_BINS="browser-host"
