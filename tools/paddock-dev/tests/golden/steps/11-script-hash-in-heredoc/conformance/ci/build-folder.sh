#!/usr/bin/env bash
# The build folder of a job; reads the helper below. A reworded comment, and a blank line, change no behaviour.

. "$(dirname "$0")/../src/util/paths.sh"
echo "build folder, changed" # trailing note
echo "tag # second"
cat <<'EOT'
# body bb
EOT
