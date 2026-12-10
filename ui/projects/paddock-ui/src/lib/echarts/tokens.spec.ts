import { chartFontStack, fontFamilies, GENERIC_FONT_FAMILIES, readPaddockTokens } from './tokens';

describe('chart fonts (user decision 345)', () => {
  it('splits a font stack into its families, quotes off', () => {
    expect(fontFamilies(`-apple-system, 'SF Pro Text', "Segoe UI", system-ui,sans-serif`)).toEqual(['-apple-system', 'SF Pro Text', 'Segoe UI', 'system-ui', 'sans-serif']);
    expect(fontFamilies('')).toEqual([]);
  });

  it('draws charts only in generic or bundled families: a named one the app does not bundle is dropped, up to the first generic', () => {
    // paddock-ui's sans stack: every named family before system-ui depends on the machine (Inter in Pitwall, round 10 P1-1).
    expect(chartFontStack(`-apple-system, 'SF Pro Text', 'Segoe UI', 'Cantarell', 'Noto Sans', system-ui, sans-serif`, new Set())).toBe('system-ui');
    // A bundled family stays first, quoted where it has a space; nothing after the first generic is ever reached.
    expect(chartFontStack(`'JetBrains Mono', Menlo, ui-monospace, monospace`, new Set(['jetbrains mono']))).toBe(`'JetBrains Mono', ui-monospace`);
    expect(chartFontStack('Inter, system-ui, sans-serif', new Set(['inter']))).toBe('Inter, system-ui');
    // No generic at all: the browser's sans-serif closes it.
    expect(chartFontStack(`'Segoe UI'`, new Set())).toBe('sans-serif');
  });

  it('knows the CSS generic families, and not the vendor names that fall through to an installed font on another OS', () => {
    for (const g of ['system-ui', 'sans-serif', 'monospace', 'ui-monospace', 'serif']) expect(GENERIC_FONT_FAMILIES).toContain(g);
    for (const v of ['-apple-system', 'BlinkMacSystemFont']) expect(GENERIC_FONT_FAMILIES as readonly string[]).not.toContain(v);
  });
});

describe('readPaddockTokens fonts (decision 345)', () => {
  it('keeps a family the document bundles, drops one it does not', () => {
    const style = vi.spyOn(window, 'getComputedStyle').mockImplementation(() => ({ colorScheme: 'dark', getPropertyValue: (n: string) => (n === '--pd-font-sans' ? "Inter, 'Segoe UI', system-ui, sans-serif" : '') }) as unknown as CSSStyleDeclaration);
    try {
      expect(readPaddockTokens().fontFamily).toBe('system-ui');
      Object.defineProperty(document, 'fonts', { value: { forEach: (cb: (f: { family: string }) => void) => cb({ family: '"Inter"' }) }, configurable: true });
      expect(readPaddockTokens().fontFamily).toBe('Inter, system-ui');
    } finally {
      style.mockRestore();
      delete (document as { fonts?: unknown }).fonts;
    }
  });
});
