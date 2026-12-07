#!/bin/sh
set -eu
# App Store Connect refuses builds made with an SDK older than iOS 27 from April 2027.
MIN=27
DEADLINE=2027-04-01
sdk=${1:-$(xcrun --sdk iphoneos --show-sdk-version)}
today=${2:-$(date -u +%F)}
major=${sdk%%.*}
if [ "$major" -ge "$MIN" ]; then
  echo "iOS SDK $sdk"
  exit 0
fi
if [ "$today" \< "$DEADLINE" ]; then
  echo "::warning title=ios-sdk::built with iOS SDK $sdk; App Store Connect requires iOS $MIN or later from $DEADLINE"
  exit 0
fi
echo "::error title=ios-sdk::iOS SDK $sdk is older than iOS $MIN, which App Store Connect requires since $DEADLINE: move the runner to Xcode $MIN or later"
exit 1
