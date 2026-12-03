import { TestBed } from '@angular/core/testing';
import { MockBackend } from '../../core/mock-backend';
import { ThemeService } from '../../core/theme.service';
import { RegisterLauncher } from '../../layout/register-launcher';
import { appProviders, fakeCharts, makeMock, settle } from '../../../testing/test-helpers';
import { DashboardPage } from './dashboard-page';

describe('DashboardPage charts on a theme switch', () => {
  let mock: MockBackend;
  afterEach(() => mock.dispose());

  it('re-themes the live charts: no chart is disposed and no new canvas is created', async () => {
    localStorage.clear();
    mock = makeMock();
    const { fake, provider } = fakeCharts();
    TestBed.configureTestingModule({ providers: [...appProviders(mock), provider, { provide: RegisterLauncher, useValue: { open: vi.fn() } }] });
    const f = TestBed.createComponent(DashboardPage);
    await settle(f, 6);
    const created = fake.instances.length;
    expect(created).toBeGreaterThanOrEqual(5);
    TestBed.inject(ThemeService).setPreference('dark');
    await settle(f, 4);
    expect(fake.instances).toHaveLength(created);
    expect(fake.instances.every((c) => !c.disposed)).toBe(true);
    expect(fake.instances.every((c) => c.themes.length >= 1)).toBe(true);
  });

  it('gives each chart its own accessible name, never empty or generic (WCAG 2.2 AA, 1.1.1)', async () => {
    localStorage.clear();
    mock = makeMock();
    TestBed.configureTestingModule({ providers: [...appProviders(mock), { provide: RegisterLauncher, useValue: { open: vi.fn() } }] });
    const f = TestBed.createComponent(DashboardPage);
    await settle(f, 6);
    const names = [...(f.nativeElement as HTMLElement).querySelectorAll('pd-chart [role=img]')].map((n) => n.getAttribute('aria-label') ?? '');
    expect(names.length).toBeGreaterThanOrEqual(5);
    expect(names.every((n) => n.trim() !== '' && n !== 'Chart')).toBe(true);
    expect(new Set(names).size).toBe(names.length);
  });
});
