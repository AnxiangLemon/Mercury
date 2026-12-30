import test from 'node:test';
import assert from 'node:assert/strict';
import { decodePbBody, isHexBody } from '../src/utils/pbPresentation.js';

test('PB input only accepts full hex, not decoded JSON or arbitrary text', () => {
  assert.equal(isHexBody('08 01\n12 00'), true);
  for (const input of ['', 'abc', '{"deviceName":"deadbeef"}', 'broken abcdef', '0xff']) {
    assert.equal(isHexBody(input), false, input);
  }
});

test('host displays parser layer warning without interpreting protocol contents', async () => {
  const result = await decodePbBody({
    decode: async () => JSON.stringify({ ok: true, messageType: 'CustomEnvelope', json: { encrypted: 'ff' }, warning: 'Missing key' }),
    decodeRaw: async () => assert.fail('successful typed result must not fall back'),
  });
  assert.equal(result.label, 'PB CustomEnvelope');
  assert.equal(result.warning, 'Missing key');
  assert.deepEqual(JSON.parse(result.text), { encrypted: 'ff' });
});

test('schema-free fallback exposes the typed decoding failure', async () => {
  const result = await decodePbBody({
    decode: async () => ({ ok: false, error: 'wire type mismatch' }),
    decodeRaw: async () => ({ text: '{"1":1}' }),
  });
  assert.equal(result.label, 'UnPb');
  assert.match(result.warning, /wire type mismatch/);
  assert.equal(result.text, '{"1":1}');
});

test('successful business decode has no extra warning', async () => {
  const result = await decodePbBody({
    decode: async () => ({ ok: true, messageType: 'Business', text: '{"name":"valid"}' }),
    decodeRaw: async () => assert.fail('unexpected fallback'),
  });
  assert.equal(result.warning, '');
  assert.equal(result.label, 'PB Business');
});
