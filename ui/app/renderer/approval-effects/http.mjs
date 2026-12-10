export default { title: 'Approve this HTTP request?', fields: [
  { label: 'Method', path: ['method'], format: 'uppercase' }, { label: 'URL', path: ['url'] },
  { label: 'Headers', path: ['headers'] }, { label: 'Body', path: ['body'] },
] };
