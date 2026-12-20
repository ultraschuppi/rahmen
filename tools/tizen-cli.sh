#!/usr/bin/env bash
# Wrapper: ruft die Tizen-CLI (tizen.bat) aus Git Bash auf
exec cmd //c "C:\\tizen-studio\\tools\\ide\\bin\\tizen.bat" "$@"
