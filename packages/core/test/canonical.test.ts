import { expect, it } from 'vitest';
import { canonicalJson } from '../src';

it('키 순서와 undefined 값에 무관하다', () => {
  expect(canonicalJson({ b: 1, a: [{ y: 2, x: undefined }] })).toBe(canonicalJson({ a: [{ y: 2 }], b: 1 }));
  expect(canonicalJson({ a: 1 })).toBe('{"a":1}');
});

it('키는 UTF-16 코드 단위 순이다 (😀 은 서로게이트 0xD83D 로 시작해 0xFFFF 보다 앞선다)', () => {
  expect(canonicalJson({ b: 1, a: 2, é: 3, '😀': 4, '\uffff': 5, 10: 6, 9: 7 })).toBe('{"10":6,"9":7,"a":2,"b":1,"é":3,"😀":4,"\uffff":5}');
});

it('null 은 null 이고, 배열 안의 undefined 는 null 이다', () => {
  expect(canonicalJson({ a: null, b: [undefined, null], c: undefined })).toBe('{"a":null,"b":[null,null]}');
});

it('문자열은 JSON.stringify 처럼 이스케이프한다 (제어 문자는 소문자 16진, U+2028 은 그대로)', () => {
  expect(canonicalJson('\u0000\u001f"\\\n\t\u2028/é😀')).toBe('"\\u0000\\u001f\\"\\\\\\n\\t\u2028/é😀"');
});

it('숫자는 JS 표기를 따른다', () => {
  expect(canonicalJson([0, -0, 1e21, 1.5e-7, 0.000001, 1e-7, 123.456, 9007199254740993, 100])).toBe('[0,0,1e+21,1.5e-7,0.000001,1e-7,123.456,9007199254740992,100]');
});
