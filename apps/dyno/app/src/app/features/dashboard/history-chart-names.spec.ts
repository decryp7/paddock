import { Component } from '@angular/core';
import { TestBed } from '@angular/core/testing';
import { PD_ECHARTS, fakeEchartsLoader } from '@decryp7/paddock-ui/chart';
import { FakeECharts } from '@decryp7/paddock-ui/testing';
import { BACKEND } from '../../core/backend';
import { MockBackend } from '../../core/mock-backend';
import { HistoryStore } from '../../state/history.store';
import { nextFrame } from '../../testing/frame';
import { ConsumersPanel, DiskTrendPanel, HistoryPanel } from './history-panels';

@Component({ imports: [HistoryPanel, DiskTrendPanel, ConsumersPanel], template: `<dy-history-panel /><dy-disk-trend-panel /><dy-consumers-panel />` })
class Host {}

describe('the dashboard history charts', () => {
  it('each has its own accessible name, never empty or generic (WCAG 2.2 AA, 1.1.1)', async () => {
    const mock = new MockBackend({ latencyMs: 0, now: () => 1_700_000_000_000 });
    TestBed.configureTestingModule({ providers: [{ provide: BACKEND, useValue: mock }, { provide: PD_ECHARTS, useValue: fakeEchartsLoader(new FakeECharts().init) }] });
    await TestBed.inject(HistoryStore).load();
    const f = TestBed.createComponent(Host);
    for (let i = 0; i < 4; i++) {
      f.detectChanges();
      await new Promise((r) => setTimeout(r));
      await nextFrame();
    }
    const names = [...(f.nativeElement as HTMLElement).querySelectorAll('pd-chart [role=img]')].map((n) => n.getAttribute('aria-label') ?? '');
    expect(names.length).toBeGreaterThanOrEqual(2);
    expect(names.every((n) => n.trim() !== '' && n !== 'Chart')).toBe(true);
    expect(new Set(names).size).toBe(names.length);
  });
});
