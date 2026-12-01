import { currentOs, currentPlatform } from './platform';

describe('platform', () => {
  it('knows the platform from the browser', () => {
    expect(currentPlatform({ platform: 'MacIntel' })).toBe('mac');
    expect(currentPlatform({ platform: '', userAgent: 'Mozilla/5.0 (iPad; CPU OS 18_0)' })).toBe('mac');
    expect(currentPlatform({ platform: 'Win32' })).toBe('other');
    expect(currentPlatform(undefined)).toBe('other');
  });

  it("takes the shell's data-platform before the browser's (the window's real OS, or the mock's)", () => {
    const doc = (platform?: string) => ({ documentElement: { dataset: platform ? { platform } : {} } as unknown as HTMLElement });
    expect(currentPlatform({ platform: 'MacIntel' }, doc('windows'))).toBe('other');
    expect(currentPlatform({ platform: 'Win32' }, doc('macos'))).toBe('mac');
    expect(currentOs({ platform: 'MacIntel' }, doc('windows'))).toBe('windows');
    expect(currentOs({ platform: 'MacIntel' }, doc('linux'))).toBe('other');
    expect(currentOs({ platform: 'Win32' }, doc())).toBe('windows');
    expect(currentOs({ platform: 'Win32' }, doc('beos'))).toBe('windows');
  });

  it('tells macOS, Windows and the rest apart; the key platform follows', () => {
    expect(currentOs({ platform: 'MacIntel' })).toBe('mac');
    expect(currentOs({ userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)' })).toBe('windows');
    expect(currentOs({ platform: 'Linux x86_64' })).toBe('other');
    expect(currentOs(undefined)).toBeDefined();
    expect(currentPlatform({ platform: 'Win32' })).toBe('other');
    expect(currentPlatform({ platform: 'MacIntel' })).toBe('mac');
  });
});
