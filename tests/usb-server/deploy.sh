#!/bin/bash
# Deploys usb-server to the machine the test boards' USB ports are plugged into.
# Usage: ./deploy.sh root@host

set -euxo pipefail

HOST=$1

cargo build --release
ssh $HOST -- systemctl stop usb-server || true
scp target/release/usb-server $HOST:/root
scp usb-server.service $HOST:/etc/systemd/system/
ssh $HOST -- 'systemctl daemon-reload; systemctl enable usb-server; systemctl restart usb-server'
