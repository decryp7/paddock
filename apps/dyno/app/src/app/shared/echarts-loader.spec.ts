import { TestBed } from '@angular/core/testing';
import { PD_ECHARTS } from '@decryp7/paddock-ui/chart';
import { loadEcharts, provideDynoEcharts } from './echarts-loader';

describe('the ECharts import', () => {
  it('reads no module while a test runs, because a first read blocks the event loop past the test timeout', async () => {
    const read: string[] = [];
    const hooks = process.getBuiltinModule('node:module').registerHooks({
      load: (url, context, next) => {
        read.push(url);
        return next(url, context);
      },
    });
    try {
      await import('./echarts-setup');
    } finally {
      hooks.deregister();
    }
    expect(read).toEqual([]);
  });
});

describe('Dyno’s pd-chart loader', () => {
  afterEach(() => vi.restoreAllMocks());

  it('is what pd-chart loads in the app', () => {
    TestBed.configureTestingModule({ providers: [provideDynoEcharts()] });
    expect(TestBed.inject(PD_ECHARTS)).toBe(loadEcharts);
  });

  it('makes no chart in a window that cannot give a canvas a 2D context, so pd-chart shows its error', async () => {
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const lib = await loadEcharts();
    expect(() => lib.init(document.createElement('div'))).toThrow('cannot draw a canvas');
  });

  it('makes a canvas chart where there is a 2D context, and registers a theme', async () => {
    const ctx = new Proxy({}, { get: (t, k) => (k in t ? (t as Record<string | symbol, unknown>)[k] : k === 'measureText' ? () => ({ width: 10 }) : () => undefined), set: () => true });
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(ctx as never);
    const lib = await loadEcharts();
    lib.registerTheme('dyno-test', {});
    const host = document.createElement('div');
    const chart = lib.init(host, 'dyno-test');
    expect(typeof chart.setOption).toBe('function');
    chart.dispose();
  });
});
