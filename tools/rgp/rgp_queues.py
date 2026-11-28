"""Card busy / idle per frame from an .rgp capture's QueueEvent chunks.

Usage: py -3 -I rgp_queues.py <capture.rgp> [--list]
Record (72 bytes, u32 words): 0-1 pci id, 2-3 queue handle, 4 type (0 submit, 1 signal,
2 wait, 3 present), 5 cmd-buffer id, 6 frame index, 8 sub index, 10-11 api id,
12-13 CPU time (QPC, capture metadata), 14-15 / 16-17 GPU start / end (capture metadata; 0 = none).
Clock frequencies are read from SystemInfo metadata. No estimated clock fallback.
"""
import struct, sys, os, collections, json
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rdf import Rdf

QUEUE_KIND = {0x0101: 'universal', 0x0304: 'compute'}


def union(iv):
    total, end = 0, None
    for a, b in sorted(iv):
        if end is None or a > end:
            total += b - a; end = b
        elif b > end:
            total += b - end; end = b
    return total


def main(path, listing=False):
    r = Rdf(path)
    system = r.named('SystemInfo')
    if len(system) != 1:
        raise ValueError('Need exactly one SystemInfo chunk with clock frequencies')
    info = json.loads(r.data(system[0]))
    def find_values(value, key):
        if isinstance(value, dict):
            for k, v in value.items():
                if k == key: yield v
                else: yield from find_values(v, key)
        elif isinstance(value, list):
            for v in value: yield from find_values(v, key)
    def frequency(key):
        values = set(find_values(info, key))
        if len(values) != 1:
            raise ValueError('Missing or ambiguous clock frequency: ' + key)
        value = values.pop()
        if not isinstance(value, (int, float)) or value <= 0:
            raise ValueError('Invalid clock frequency: ' + key)
        return value
    cpu_hz = frequency('cpuTimeClockFreq')
    gpu_hz = frequency('gpuCounterFreq')
    kinds = {}
    for c in r.named('QueueInfo'):
        d = r.data(c)
        if c['version'] != 1 or len(d) != 32: raise ValueError('Unsupported QueueInfo layout')
        h, = struct.unpack_from('<Q', d, 8); k, = struct.unpack_from('<H', d, 24)
        kinds[h] = QUEUE_KIND.get(k, f'kind{k:#x}')
    ev = []
    for c in r.named('QueueEvent'):
        d = r.data(c)
        if c['version'] != 1 or len(d) != 72: raise ValueError('Unsupported QueueEvent layout')
        w = struct.unpack('<18I', d)
        q = w[2] | w[3] << 32; cpu = w[12] | w[13] << 32
        g0 = w[14] | w[15] << 32; g1 = w[16] | w[17] << 32
        ev.append(dict(q=q, type=w[4], frame=w[6], cpu=cpu, g0=g0, g1=g1))
    subs = [e for e in ev if e['type'] == 0 and e['g0'] and e['g1'] >= e['g0']]
    if len(subs) < 2:
        print('no timed submissions'); return
    ms = lambda ticks: ticks / gpu_hz * 1e3
    print(f'{len(ev)} queue events, {len(subs)} timed submissions; GPU timestamp clock {gpu_hz/1e6:g} MHz; CPU clock {cpu_hz/1e6:g} MHz')
    print('Submission-envelope estimates, not per-event active execution or whole-frame utilization.')
    presents = sorted(e['cpu'] for e in ev if e['type'] == 3)
    if len(presents) > 1:
        gaps = [(b - a) / cpu_hz * 1e3 for a, b in zip(presents, presents[1:])]
        print(f'presents: {len(presents)}, CPU time between them (ms): ' + ', '.join(f'{g:.1f}' for g in gaps))
    byframe = collections.defaultdict(list)
    for e in subs:
        byframe[e['frame']].append(e)
    labels = {q: 'queue' + str(i) for i, q in enumerate(sorted(kinds))}
    print('frame   subs  span_ms  busy_any_ms  idle_ms  ' + '  '.join(f'{labels[q]}:{kinds[q]}' for q in sorted(kinds)))
    previous_hi = None
    for f in sorted(byframe):
        es = byframe[f]
        lo = min(e['g0'] for e in es); hi = max(e['g1'] for e in es)
        if previous_hi is not None and lo < previous_hi:
            print('Warning: submissions for adjacent frame labels overlap; rows are not disjoint frame windows.')
        previous_hi = hi
        busy = union([(e['g0'], e['g1']) for e in es])
        perq = [ms(union([(e['g0'], e['g1']) for e in es if e['q'] == q])) for q in sorted(kinds)]
        print(f'{f:6x} {len(es):5d} {ms(hi-lo):8.1f} {ms(busy):11.1f} {ms(hi-lo-busy):8.1f}  ' +
              '  '.join(f'{p:14.1f}' for p in perq))
    r.close()
    if listing:
        base = min(e['g0'] for e in subs)
        for e in sorted(subs, key=lambda e: e['g0']):
            print(f"{e['frame']:6x} {kinds.get(e['q'], '?'):9s} start {ms(e['g0']-base):8.2f} ms  len {ms(e['g1']-e['g0']):7.2f} ms")


if __name__ == '__main__':
    main(sys.argv[1], '--list' in sys.argv)
