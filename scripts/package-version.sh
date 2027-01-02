#!/usr/bin/env bash
# Print the package-manager version for a release version.
#
# Debian and RPM both sort a hyphenated prerelease suffix above the plain
# release: dpkg reads 0.0.1-beta.1 as upstream 0.0.1 with revision beta.1, so
# 0.0.1-beta.1 > 0.0.1 and installing the final release over the beta is a
# downgrade. Joining the suffix with "~" sorts it below everything instead:
# 0.0.1~beta.1 < 0.0.1 < 0.0.1~rc.1.
#
# Usage: scripts/package-version.sh <version>
set -euo pipefail

version="${1:-}"
if [ -z "$version" ]; then
  echo "usage: $0 <version>" >&2
  exit 2
fi

version="${version#v}"
printf '%s\n' "${version//-/\~}"
