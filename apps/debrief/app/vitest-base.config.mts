// Extra Vitest settings for `ng test` (angular.json "runnerConfig"); the Angular builder supplies the rest.
import { paddockVitest } from '../../../ui/vitest-preset.mts';

export default paddockVitest({
  // A spy (vi.spyOn on a prototype or a service) is put back after every test, so a patch cannot leak into later specs.
  restoreMocks: true,
});
