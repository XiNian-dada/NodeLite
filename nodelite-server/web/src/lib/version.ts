interface ParsedVersion {
  core: number[];
  prerelease: string[] | null;
}

function parseVersion(raw: string): ParsedVersion {
  const normalized = normalizeVersionTag(raw).split('+', 1)[0] ?? '';
  const dashIndex = normalized.indexOf('-');
  const corePart = dashIndex >= 0 ? normalized.slice(0, dashIndex) : normalized;
  const prereleasePart = dashIndex >= 0 ? normalized.slice(dashIndex + 1) : '';
  return {
    core: corePart.split('.').map((segment) => parseInt(segment, 10) || 0),
    prerelease: prereleasePart ? prereleasePart.split('.') : null,
  };
}

function comparePrereleaseIdentifiers(left: string, right: string): number {
  const leftNumeric = /^\d+$/.test(left);
  const rightNumeric = /^\d+$/.test(right);
  if (leftNumeric && rightNumeric) {
    return Number(left) - Number(right);
  }
  if (leftNumeric !== rightNumeric) {
    return leftNumeric ? -1 : 1;
  }
  if (left === right) return 0;
  return left < right ? -1 : 1;
}

/**
 * SemVer-compatible version comparison (with dotted-segment fallback for legacy inputs).
 * Returns <0 if left < right, 0 if equal, >0 if left > right.
 * Build metadata (`+...`) is ignored; a prerelease (`-...`) has lower precedence than
 * its corresponding stable release (e.g. `3.1.0-rc.9` < `3.1.0`).
 */
export function compareVersions(left: string, right: string): number {
  const a = parseVersion(left);
  const b = parseVersion(right);
  const maxCore = Math.max(a.core.length, b.core.length);
  for (let i = 0; i < maxCore; i++) {
    const diff = (a.core[i] || 0) - (b.core[i] || 0);
    if (diff !== 0) return diff;
  }

  if (!a.prerelease && !b.prerelease) return 0;
  if (!a.prerelease) return 1;
  if (!b.prerelease) return -1;

  const minPre = Math.min(a.prerelease.length, b.prerelease.length);
  for (let i = 0; i < minPre; i++) {
    const diff = comparePrereleaseIdentifiers(a.prerelease[i]!, b.prerelease[i]!);
    if (diff !== 0) return diff;
  }
  return a.prerelease.length - b.prerelease.length;
}

/** Strip a leading `v`/`V` from a release tag (e.g. "v2.3.0" → "2.3.0"). */
export function normalizeVersionTag(tag: string): string {
  return String(tag).trim().replace(/^v/i, '');
}

/** True for stable release tags; prerelease/test suffixes require explicit install. */
export function isStableVersionTag(tag: string): boolean {
  return /^\d+(?:\.\d+)*(?:\+[0-9A-Za-z.-]+)?$/.test(normalizeVersionTag(tag));
}

/** True when `latest` is strictly newer than `current` (tags `v`-tolerant). */
export function isNewerVersion(latest: string, current: string): boolean {
  return compareVersions(normalizeVersionTag(latest), normalizeVersionTag(current)) > 0;
}
