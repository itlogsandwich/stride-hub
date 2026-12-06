// config.toml [theme] → one `:root { … }` rule. A stylesheet rule, unlike inline styles,
// lets a later style.css override any variable.

// Config values go inside one declaration each; drop characters that could end it. A typo
// like an unclosed "(" or "'" would swallow the rest of the rule, so such a value is dropped
// alone (it falls back to the default) instead of taking every later setting with it.
// Font names sit inside "…", where an apostrophe is harmless, so `quoted` skips that check.
const count = (s, c) => s.split(c).length - 1;
function clean(v, quoted = false) {
  const s = String(v);
  const broken = count(s, '(') !== count(s, ')') || s.includes('/*') || (!quoted && count(s, "'") % 2 === 1);
  return broken ? '' : s.replace(/[;{}"\\<>]/g, '');
}

export function themeCss(t) {
  const vars = {
    '--width': `${clean(t.width)}px`,
    '--radius': `${clean(t.radius)}px`,
    '--opacity': clean(t.opacity),
    '--bg': clean(t.background),
    '--text': clean(t.text),
    '--muted': clean(t.muted),
    '--selected': clean(t.selected),
    '--insert-accent': clean(t.insertAccent),
    '--normal-accent': clean(t.normalAccent),
    '--font': `"${clean(t.font, true)}"`,
    '--mono-font': `"${clean(t.monoFont, true)}"`,
    '--query-size': `${clean(t.querySize)}px`,
  };
  return `:root { ${Object.entries(vars).map(([k, v]) => `${k}: ${v};`).join(' ')} }`;
}
