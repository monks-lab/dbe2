// Each analysis setting in Settings changes a real run the way its description says.
import { beforeAll, describe, expect, it } from 'vitest';
import databaseService from '../services/api/databaseService';
import { DEFAULT_APP_SETTINGS, initAppSettings, settingsToProcessingOptions, type AppSettings } from '../services/appSettings';
import { validPipeline } from './validPipeline';

beforeAll(async () => {
  await initAppSettings();
});

async function run(files: Record<string, string>, patch: Partial<AppSettings>, targets: string[]) {
  const opts = { ...(await settingsToProcessingOptions({ ...DEFAULT_APP_SETTINGS, ...patch })),
    // A budget below the Settings minimum, so a 60-row file reaches it.
    ...(patch.maxFdCombinations ? { maxFdCombinations: patch.maxFdCombinations } : {}), namingMode: 'rules' as const };
  const input = Object.entries(files).map(([n, c]) => new File([c], n));
  const r = (await databaseService.processFiles(input, validPipeline(targets), undefined, opts)) as any;
  expect(r.success).toBe(true);
  const file = (n: string) => r.outputFiles.find((f: any) => f.name === n)?.content;
  const fds: Array<{ lhs: string[]; rhs: string; confidence: number }> = file('functional_dependencies.json') ?? [];
  return { r, file, fds: fds.map(f => `${f.lhs.join(',')}->${f.rhs}`), approx: fds.filter(f => f.confidence < 1).length };
}

// Orders with two banner rows, customer -> city exact, customer -> country violated by one row.
const orders = ['Quarterly export,,,,,,', 'Generated 2026-01-01,,,,,,', 'order_id,customer,city,country,product,note,amount'];
for (let i = 0; i < 60; i++) {
  const c = i % 6;
  orders.push(`${100 + i},Customer ${c},City ${c % 3},${i === 7 ? 'Country X' : `Country ${c % 3}`},P${i % 7},${i % 4 ? `n${i % 5}` : ''},${i * 3}.5`);
}
const one = { 'orders.csv': orders.join('\n') };
const full = ['4NF', 'SQL Generator'];

describe('Settings change the analysis', () => {
  it('skip preamble rows finds the real header row', async () => {
    expect((await run(one, {}, ['1NF'])).r.relations1NF[0].attributes[0]).toBe('order_id');
    expect((await run(one, { skipPreambleRows: false }, ['1NF'])).r.relations1NF[0].attributes[0]).toBe('Quarterly export');
  });

  it('approximate FDs: reported by confidence, used for the schema only when accepted', async () => {
    // The one wrong country is what makes the dependency approximate. Without a language model it is left as it is.
    expect((await run(one, {}, full)).approx).toBeGreaterThan(0);
    const asFound = { repairAnomalies: false };
    const base = await run(one, asFound, full);
    expect(base.approx).toBeGreaterThan(0);
    expect((await run(one, { ...asFound, acceptApproximateFDs: true, minFdConfidence: 0.99 }, full)).approx).toBe(0);
    const accepted = await run(one, { ...asFound, acceptApproximateFDs: true }, full);
    expect(accepted.r.relations4NF.map((x: any) => x.name)).not.toEqual(base.r.relations4NF.map((x: any) => x.name));
  });

  it('complete determinants only keeps columns with blanks out of the left side', async () => {
    expect((await run(one, {}, ['FD Miner'])).fds.some(f => f.split('->')[0].includes('note'))).toBe(false);
    expect((await run(one, { completeDeterminantsOnly: false }, ['FD Miner'])).fds.some(f => f.split('->')[0].includes('note'))).toBe(true);
  });

  it('minimum rows for non-key determinants drops dependencies in small tables', async () => {
    expect((await run(one, {}, ['FD Miner'])).fds).toContain('customer->city');
    expect((await run(one, { minRowsForNonKeyDeterminants: 100 }, ['FD Miner'])).fds).not.toContain('customer->city');
  });

  it('FD sampling and the deterministic budget are reported in the logs', async () => {
    const sampled = await run(one, { fdSampleSize: 10 }, ['FD Miner']);
    expect(sampled.r.logs.join('\n')).toMatch(/mined on a \d+-row sample/);
    const capped = await run(one, { deterministicFdBudget: true, maxFdCombinations: 3 }, ['FD Miner']);
    expect(capped.r.logs.join('\n')).toMatch(/FD search stopped/);
  });

  it('near-key ratio prunes almost-unique columns on large tables', async () => {
    const rows = ['id,code,grp,label'];
    for (let i = 0; i < 300; i++) rows.push(`${i},${i < 290 ? `c${i}` : 'dup'},${i % 5},L${i % 5}`);
    const nk = { 'nk.csv': rows.join('\n') };
    expect((await run(nk, {}, ['FD Miner'])).fds).not.toContain('code->grp');
    expect((await run(nk, { nearKeyRatio: 1 }, ['FD Miner'])).fds).toContain('code->grp');
  });

  it('null semantics decides whether blanks match each other', async () => {
    const rows = ['emp,dept,manager'];
    for (let i = 0; i < 30; i++) rows.push(`${i},${i % 3 === 0 ? '' : `D${i % 2}`},${i % 3 === 0 ? `M${i}` : `MD${i % 2}`}`);
    const nl = { 'nl.csv': rows.join('\n') };
    expect((await run(nl, { completeDeterminantsOnly: false }, ['FD Miner'])).fds).not.toContain('dept->manager');
    expect((await run(nl, { completeDeterminantsOnly: false, fdNullSemantics: 'distinct' }, ['FD Miner'])).fds).toContain('dept->manager');
  });

  it('SQL options shape the generated DDL', async () => {
    const plain: string = (await run(one, {}, full)).file('database_schema.sql');
    expect(plain).not.toMatch(/DROP TABLE/);
    expect(plain).toMatch(/^--/m);
    const all: string = (await run(one, { sqlIncludeDropTable: true, sqlIncludeFkIndexes: true, sqlIncludeComments: false }, full)).file('database_schema.sql');
    expect(all).toMatch(/DROP TABLE/);
    expect(all).toMatch(/CREATE INDEX/);
    expect(all).not.toMatch(/^--/m);
  });
});

describe('Settings change multi-file runs', () => {
  const customers = ['cust,name'];
  for (let i = 0; i < 20; i++) customers.push(`C${i},Name ${i}`);
  const sales = ['oid,cust,qty'];
  for (let i = 0; i < 60; i++) sales.push(`${i},${i === 5 ? 'C99' : `C${i % 19}`},${i % 7}`);
  const two = { 'customers.csv': customers.join('\n'), 'orders.csv': sales.join('\n') };
  const links = async (patch: Partial<AppSettings>) => (await run(two, patch, ['3NF', 'Relation Detector'])).r.crossTableRelationships.length;

  it('foreign-key thresholds decide which links are found', async () => {
    expect(await links({})).toBe(1);
    expect(await links({ fkMinContainment: 0.99 })).toBe(0);
    expect(await links({ fkMinScore: 1 })).toBe(0);
  });

  it('merge overlapping files joins files with the same columns', async () => {
    const a = ['id,x'], b = ['id,x'];
    for (let i = 0; i < 20; i++) {
      a.push(`${i},v${i}`);
      b.push(`${i + 10},v${i + 10}`);
    }
    const files = { 'a.csv': a.join('\n'), 'b.csv': b.join('\n') };
    expect((await run(files, {}, ['3NF'])).r.relations.length).toBe(2);
    const merged = await run(files, { mergeOverlappingFiles: true }, ['3NF']);
    expect(merged.r.isMultiTable ? merged.r.relations.length : 1).toBe(1);
  });
});
