import { TestBed } from '@angular/core/testing';
import { PD_ECHARTS } from '@decryp7/paddock-ui/chart';
import { provideSpotterEcharts } from './echarts';

describe('the Spotter ECharts loader', () => {
  it('loads the tree-shaken ECharts lazily with init and registerTheme, and draws nothing', async () => {
    TestBed.configureTestingModule({ providers: [provideSpotterEcharts()] });
    const lib = await TestBed.inject(PD_ECHARTS)();
    expect(typeof lib.init).toBe('function');
    expect(typeof lib.registerTheme).toBe('function');
  });
});
