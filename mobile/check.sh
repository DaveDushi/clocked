#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p DerivedData
xcrun --sdk macosx swiftc Shared/PhoneSession.swift App/Hours.swift App/EntryDraft.swift Tests/SessionTests.swift Tests/HoursTests.swift -o DerivedData/session-tests
DerivedData/session-tests
xcodegen generate
xcodebuild -project Clocked.xcodeproj -scheme Clocked -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath DerivedData \
  build
