import js from '@eslint/js';
import hooks from 'eslint-plugin-react-hooks';
import globals from 'globals';
import tseslint from 'typescript-eslint';

export default tseslint.config(
  { ignores: ['dist', 'node_modules', 'test-results', 'playwright-report'] },
  {
    files: ['src/**/*.{ts,tsx}', 'e2e/**/*.ts', '*.config.ts'],
    extends: [js.configs.recommended, ...tseslint.configs.strictTypeChecked],
    languageOptions: {
      globals: globals.browser,
      parserOptions: { project: ['./tsconfig.app.json', './tsconfig.node.json'], tsconfigRootDir: import.meta.dirname },
    },
    plugins: { 'react-hooks': hooks },
    rules: {
      ...hooks.configs.recommended.rules,
      '@typescript-eslint/restrict-template-expressions': ['error', { allowNumber: true }],
      '@typescript-eslint/no-confusing-void-expression': ['error', { ignoreArrowShorthand: true }],
      // Markup may only come from React elements.
      'no-restricted-syntax': [
        'error',
        { selector: "JSXAttribute[name.name='dangerouslySetInnerHTML']", message: 'Render text instead of markup.' },
        { selector: "CallExpression[callee.name='fetch']", message: 'Use the API client.' },
        { selector: "MemberExpression[object.name=/^(localStorage|sessionStorage)$/]", message: 'Tokens and data stay in memory.' },
      ],
    },
  },
  { files: ['src/api/client.ts', 'src/**/*.test.{ts,tsx}', 'src/test/*', 'e2e/**/*.ts'], rules: { 'no-restricted-syntax': 'off' } },
);
