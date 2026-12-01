import { afterEach, describe, expect, it, vi } from 'vitest';
import { formatKeybinding, isMac } from './keybinding';

// Regression (nightly run 9485, Debrief in WebKit on Linux: 201 failures): `isMac()` read `navigator.platform` alone, which is
// `Linux x86_64` there while the user agent says Macintosh, and the shell (`currentPlatform`) and the e2e helpers (`isMacNavigator`)
// take the Mac from either. One definition: the shared `currentPlatform`.
const SAFARI = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15';
const CHROME_WIN = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36';

describe('isMac', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    delete document.documentElement.dataset['platform'];
  });

  it('is a Mac when the user agent says so, though navigator.platform does not', () => {
    vi.stubGlobal('navigator', { platform: 'Linux x86_64', userAgent: SAFARI });
    expect(isMac()).toBe(true);
    expect(formatKeybinding('Mod+K')).toContain('⌘');
  });

  it('is a Mac when navigator.platform says so', () => {
    vi.stubGlobal('navigator', { platform: 'MacIntel', userAgent: '' });
    expect(isMac()).toBe(true);
  });

  it('is not a Mac on Windows or Linux', () => {
    vi.stubGlobal('navigator', { platform: 'Win32', userAgent: CHROME_WIN });
    expect(isMac()).toBe(false);
    vi.stubGlobal('navigator', { platform: 'Linux x86_64', userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15' });
    expect(isMac()).toBe(false);
  });

  it("follows the shell's data-platform on <html> before the navigator", () => {
    vi.stubGlobal('navigator', { platform: 'MacIntel', userAgent: SAFARI });
    document.documentElement.dataset['platform'] = 'windows';
    expect(isMac()).toBe(false);
  });
});
