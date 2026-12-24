import { readFileSync, statSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

export const reference = JSON.parse(readFileSync(new URL('./reference-authority.json', import.meta.url)));

export function compare(actual) {
  if (!actual || typeof actual !== 'object' || Array.isArray(actual)) throw new TypeError('expected a sanitized JSON object');
  const differences = [];
  for (const key of Object.keys(reference)) {
    if (!Object.hasOwn(actual, key)) differences.push(key + ': missing');
    else if (!isDeepStrictEqual(actual[key], reference[key])) differences.push(key + ': mismatch');
  }
  // Report only the number rather than printing unknown field names/content.
  const extras = Object.keys(actual).filter(key => !Object.hasOwn(reference, key)).length;
  if (extras) differences.push('unexpected observation fields: ' + extras);
  return differences;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 3) {
    console.error('usage: node compare.mjs <sanitized-observations.json>');
    process.exitCode = 2;
  } else {
    try {
      const input = process.argv[2];
      if (!statSync(input).isFile() || statSync(input).size > 1024 * 1024) throw Error('invalid input');
      const errors = compare(JSON.parse(readFileSync(input, 'utf8')));
      if (errors.length) {
        console.error(errors.join('\n'));
        process.exitCode = 1;
      } else {
        console.log('PASS: ' + Object.keys(reference).length + ' synthetic authority projections match');
      }
    } catch {
      console.error('Could not read a bounded sanitized observation object.');
      process.exitCode = 2;
    }
  }
}
