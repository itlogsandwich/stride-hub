// Labels and glyphs for result rows. Pure, so it runs under `node --test`.

const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

export function countLabel(route, rows, capped = false) {
  if (route === 'windows') return plural(rows.length, 'window', 'windows');
  if (route === 'files') {
    const n = plural(rows.filter((r) => r.kind === 'file').length, 'file', 'files');
    return capped ? `${n} (list capped)` : n;
  }
  if (route === 'command') return plural(rows.filter((r) => r.kind === 'command').length, 'recent command', 'recent commands');
  return plural(rows.filter((r) => r.kind !== 'info').length, 'result', 'results');
}

// `loading`: the first app scan hasn't finished yet.
export function emptyText(route, loading = false) {
  if (route === 'windows') return 'No windows';
  if (route === 'command') return 'No recent commands';
  if (route === 'files') return loading ? 'Searching your files…' : 'No files found';
  return loading ? 'Finding your apps…' : 'No apps found';
}

// What the second-action key does on this row, named with the user's own binding.
const ALT = { run: 'in terminal', command: 'in terminal', file: 'opens folder' };
export const altNote = (kind, key) => (key && ALT[kind] ? `${key} ${ALT[kind]}` : '');

// The quiet line shown when an update is ready to install from the tray.
export const updateLine = (version) => (version ? `Stride ${version} is ready — tray → Update` : '');

// Fixed glyphs by kind; never built from row text. `null`: use the row's icon or a letter.
const GLYPHS = { calc: '=', run: '>_', command: '>_', info: '!', web: 'globe' };
export const glyphFor = (kind) => GLYPHS[kind] ?? null;
