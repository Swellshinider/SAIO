import { PRIORITIES, TASK_STATUSES } from '../../core/models';
import { priorityTone, statusTone } from './task-tone';

describe('task tones', () => {
  it('maps every status to a tone, with a neutral Open and a success Done', () => {
    expect(TASK_STATUSES.map(statusTone)).toEqual(['neutral', 'info', 'warning', 'success']);
  });

  it('maps every priority to a tone, from neutral Low to danger Critical', () => {
    expect(PRIORITIES.map(priorityTone)).toEqual(['neutral', 'info', 'warning', 'danger']);
  });
});
