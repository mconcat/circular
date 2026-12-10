import { LifecycleWord } from '@circular/protocol/tables';
import { pipelineHealthPageFromValue as recordedPage } from '../../protocol/src/internal/observation-values.js';

const NOT_STANDING = 'not_standing';
const pipelineStands = word => word !== null && LifecycleWord.find(entry => entry.as_str === word).pipeline_stands;

export function pipelineHealthPageFromValue(value) {
  const page = recordedPage(value);
  if (page.anchor.storage === null && pipelineStands(page.anchor.lifecycle)) return page;
  return { ...page, items: page.items.map(row => ({ ...row, state: NOT_STANDING, recorded: row.state })) };
}
