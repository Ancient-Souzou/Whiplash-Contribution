"""Per-pipeline register table from an .rgp capture (no RGP window needed).

Usage: py -3 -I rgp_pipelines.py <capture.rgp> [out.tsv]
Reads every CodeObject chunk (an AMDGPU ELF with PAL msgpack metadata) and the
PsoCorrelation chunk (API PSO hash <-> driver internal pipeline hash), and writes
one row per hardware stage: internal hash, API PSO hash, stage, wave size,
VGPRs, SGPRs, scratch allocation bytes (not necessarily spill-only), LDS bytes, API shader hash.
"""
import struct, sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rdf import Rdf


def unpack(b, i=0):
    """Minimal msgpack decoder: returns (value, next index)."""
    t = b[i]
    if t <= 0x7f: return t, i + 1
    if t >= 0xe0: return t - 0x100, i + 1
    if 0x80 <= t <= 0x8f: return _map(b, i + 1, t & 0xf)
    if 0x90 <= t <= 0x9f: return _arr(b, i + 1, t & 0xf)
    if 0xa0 <= t <= 0xbf: n = t & 0x1f; return b[i+1:i+1+n].decode('latin1'), i + 1 + n
    if t == 0xc0: return None, i + 1
    if t == 0xc2: return False, i + 1
    if t == 0xc3: return True, i + 1
    fixed = {0xcc: '<B', 0xcd: '>H', 0xce: '>I', 0xcf: '>Q', 0xd0: '>b', 0xd1: '>h', 0xd2: '>i', 0xd3: '>q',
             0xca: '>f', 0xcb: '>d'}
    if t in fixed:
        f = fixed[t]; n = struct.calcsize(f); return struct.unpack(f, b[i+1:i+1+n])[0], i + 1 + n
    if t in (0xd9, 0xda, 0xdb, 0xc4, 0xc5, 0xc6):
        w = {0xd9: 1, 0xda: 2, 0xdb: 4, 0xc4: 1, 0xc5: 2, 0xc6: 4}[t]
        n = int.from_bytes(b[i+1:i+1+w], 'big'); s = b[i+1+w:i+1+w+n]
        return (s.decode('latin1') if t >= 0xd9 else s), i + 1 + w + n
    if t in (0xdc, 0xdd):
        w = 2 if t == 0xdc else 4; n = int.from_bytes(b[i+1:i+1+w], 'big'); return _arr(b, i + 1 + w, n)
    if t in (0xde, 0xdf):
        w = 2 if t == 0xde else 4; n = int.from_bytes(b[i+1:i+1+w], 'big'); return _map(b, i + 1 + w, n)
    raise ValueError(f'msgpack type {t:#x} at {i}')


def _arr(b, i, n):
    out = []
    for _ in range(n):
        v, i = unpack(b, i); out.append(v)
    return out, i


def _map(b, i, n):
    out = {}
    for _ in range(n):
        k, i = unpack(b, i); v, i = unpack(b, i); out[k] = v
    return out, i


def elf_metadata(elf):
    """The NT_AMDGPU_METADATA (type 32) note of a 64-bit AMDGPU ELF, decoded."""
    if elf[:6] != b'\x7fELF\x02\x01': raise ValueError('Expected little-endian ELF64')
    shoff, = struct.unpack_from('<Q', elf, 0x28)
    shentsize, shnum = struct.unpack_from('<HH', elf, 0x3A)
    for s in range(shnum):
        o = shoff + s * shentsize
        stype, = struct.unpack_from('<I', elf, o + 4)
        if stype != 7:  # SHT_NOTE
            continue
        off, size = struct.unpack_from('<QQ', elf, o + 0x18)
        p = off
        while p < off + size:
            nsz, dsz, ntype = struct.unpack_from('<III', elf, p)
            name_end = p + 12 + ((nsz + 3) & ~3)
            if ntype == 32:
                return unpack(elf, name_end)[0]
            p = name_end + ((dsz + 3) & ~3)
    return None


def hx(words):
    if isinstance(words, list):
        return ''.join(f'{w:016x}' for w in reversed(words))
    return f'{words:x}' if isinstance(words, int) else str(words)


def main(path, out=None):
    r = Rdf(path)
    pso = {}
    pc = r.named('PsoCorrelation')
    if pc:
        if len(pc) != 1 or pc[0]['version'] != 3: raise ValueError('Unsupported PsoCorrelation layout')
        d = r.data(pc[0]); n, = struct.unpack('<I', r.header(pc[0]))
        es = 96
        if len(d) != n * es: raise ValueError('Invalid PsoCorrelation count/size')
        for i in range(0, len(d) - es + 1, es):
            api, = struct.unpack_from('<Q', d, i + 8)
            internal = d[i+16:i+32].hex()
            pso.setdefault(internal, f'{api:016x}')
    rows = []
    for c in r.named('CodeObject'):
        header = r.header(c)
        if c['version'] != 2 or len(header) != 24: raise ValueError('Unsupported CodeObject layout')
        internal = header[8:24].hex()
        try:
            md = elf_metadata(r.data(c))
        except Exception as e:  # keep going on odd objects
            rows.append([internal, pso.get(internal, ''), 'error', str(e)]); continue
        if not md:
            continue
        for p in md.get('amdpal.pipelines', []):
            shaders = p.get('.shaders', {})
            for stage, hw in p.get('.hardware_stages', {}).items():
                api_hash = ''
                for sname, sh in shaders.items():
                    if stage in (sh.get('.hardware_mapping') or []):
                        api_hash = hx(sh.get('.api_shader_hash', '')) + ':' + sname.lstrip('.')
                rows.append([internal, pso.get(internal, ''), stage.lstrip('.'), hw.get('.wavefront_size', ''),
                             hw.get('.vgpr_count', ''), hw.get('.sgpr_count', ''),
                             hw.get('.scratch_memory_size', 0), hw.get('.lds_size', 0), api_hash])
    r.close()
    if any(len(row) != 9 for row in rows): raise ValueError('Incomplete metadata: one or more code objects failed to parse')
    head = ['internal_hash', 'api_pso_hash', 'stage', 'wave', 'vgprs', 'sgprs', 'scratch', 'lds', 'api_shader']
    text = '\t'.join(head) + '\n' + '\n'.join('\t'.join(map(str, x)) for x in rows) + '\n'
    if out:
        open(out, 'w').write(text)
    else:
        sys.stdout.write(text)
    spill = [x for x in rows if len(x) > 6 and isinstance(x[6], int) and x[6] > 0]
    big = [x for x in rows if len(x) > 4 and isinstance(x[4], int) and x[4] >= 192]
    print(f'{len(rows)} stages in {len(r.named("CodeObject"))} code objects; '
          f'{len(spill)} with scratch; {len(big)} at >= 192 VGPRs', file=sys.stderr)


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None)
