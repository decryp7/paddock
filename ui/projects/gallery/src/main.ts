import { bootstrapApplication } from '@angular/platform-browser';
import { Gallery } from './app/gallery';

// `pd-chart` loads its own tree-shaken ECharts (PD_ECHARTS' default).
bootstrapApplication(Gallery).catch((e: unknown) => console.error(e));
