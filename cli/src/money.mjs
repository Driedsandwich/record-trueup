// Amounts are BigInt units with 7 decimals, as in the contract.
export const UNIT = 10_000_000n;

const ERRORS = {
  1: 'BadConfig', 2: 'BadAmount', 3: 'NoSuchRecord', 4: 'NoSuchEntry', 5: 'AlreadyClaimed',
  6: 'BadProof', 7: 'OverClaimed', 8: 'TooFarBehind', 9: 'SameRate',
};

export function parseAmount(text) {
  const match = /^(\d+)(?:\.(\d{1,7}))?$/.exec(String(text).trim());
  if (!match) throw new Error(`not an amount with up to 7 decimals: ${text}`);
  return BigInt(match[1]) * UNIT + BigInt((match[2] ?? '').padEnd(7, '0'));
}

export function formatAmount(units) {
  const sign = units < 0n ? '-' : '';
  const value = units < 0n ? -units : units;
  const fraction = String(value % UNIT).padStart(7, '0').replace(/0+$/, '').padEnd(2, '0');
  return `${sign}${value / UNIT}.${fraction}`;
}

/** What `shares` earn at `rate`, rounded down like a payment. */
export const earned = (shares, rate) => (shares * rate) / UNIT;

/** What a correction from one rate to another is worth to `shares`; negative if it was overpaid. */
export const difference = (shares, from, to) => (to > from ? earned(shares, to - from) : -earned(shares, from - to));

/** What the manager must bring for `shares` at `rate`, rounded up. */
export const cost = (shares, rate) => (shares * rate + UNIT - 1n) / UNIT;

export function contractError(error) {
  const code = /Error\(Contract, #(\d+)\)/.exec(String(error?.message ?? error))?.[1];
  return code && (ERRORS[code] ?? `Contract error ${code}`);
}

/** One line a person or an agent can act on. */
export function explain(error) {
  if (error?.issues) return error.issues.map((issue) => `${issue.path.join('.')}: ${issue.message}`).join('; ');
  const name = contractError(error);
  return name ? `the contract refused: ${name}` : String(error?.message ?? error).split('\n')[0];
}
