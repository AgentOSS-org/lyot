export default [{
  files: ['**/*.{js,mjs}'],
  rules: {
    'no-duplicate-case':'error', 'no-dupe-keys':'error', 'no-func-assign':'error',
    'no-unreachable':'error', 'no-unsafe-finally':'error', 'no-unsafe-negation':'error',
    'no-unused-vars':['error',{args:'none',caughtErrors:'none'}],
    'no-constant-condition':'error','no-async-promise-executor':'error',
  },
}]
