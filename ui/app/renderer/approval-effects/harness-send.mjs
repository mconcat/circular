import { harnessActionWords } from '../record-words.mjs';

export default { title: 'Approve this request?', fields: [
  { label: 'Action', path: ['action'], words: harnessActionWords },
  { label: 'Summary', path: ['summary'] },
] };
