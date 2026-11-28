"""Read RDF v3 metadata/chunks. Specification: GPUOpen-Drivers/libamdrdf.

Independent limited Python reader. Compressed payloads deliberately fail closed;
use AMD's official libamdrdf for Zstd. Only bounded, uncompressed payloads supported.
"""
import os
import struct


class Rdf:
    MAX_CHUNK = 512 * 1024 * 1024

    def __init__(self, path):
        self.f = open(path, 'rb')
        self.size = os.fstat(self.f.fileno()).st_size
        self.chunks = []
        try:
            ident, version, reserved, offset, size = struct.unpack('<8sIIqq', self._read(0, 32))
            if ident != b'AMD_RDF ' or version != 3 or reserved:
                raise ValueError('Unsupported or invalid RDF header; expected v3')
            if size % 64:
                raise ValueError('Invalid RDF index size')
            index = self._read(offset, size)
            counts = {}
            for i in range(0, size, 64):
                name, compression, reserved, version, ho, hs, do, ds, uncompressed = struct.unpack_from('<16sB3sIqqqqq', index, i)
                if reserved != bytes(3) or compression not in (0, 1):
                    raise ValueError('Invalid chunk compression/reserved fields')
                short = name.split(b'\0')[0]
                if name[len(short):].strip(b'\0'):
                    raise ValueError('Invalid embedded NUL in chunk name')
                name = short.decode('utf-8')
                self._bounds(ho, hs)
                self._bounds(do, ds)
                if uncompressed < 0 or (compression == 0 and uncompressed != 0):
                    raise ValueError('Invalid uncompressed chunk size')
                number = counts.get(name, 0)
                counts[name] = number + 1
                self.chunks.append(dict(name=name,index=number,version=version,hoff=ho,hsize=hs,doff=do,dsize=ds,usize=uncompressed,comp=compression))
        except Exception:
            self.f.close()
            raise

    def _bounds(self, offset, size):
        if offset < 0 or size < 0 or offset + size > self.size or size > self.MAX_CHUNK:
            raise ValueError('Chunk/index outside file or exceeds reader size limit')

    def _read(self, offset, size):
        self._bounds(offset, size)
        self.f.seek(offset)
        result = self.f.read(size)
        if len(result) != size:
            raise ValueError('Truncated RDF data')
        return result

    def header(self, chunk):
        return self._read(chunk['hoff'], chunk['hsize'])

    def data(self, chunk):
        if chunk['comp']:
            raise ValueError('Zstd-compressed RDF chunk unsupported; use official libamdrdf')
        return self._read(chunk['doff'], chunk['dsize'])

    def named(self, name):
        return [chunk for chunk in self.chunks if chunk['name'] == name]

    def close(self):
        self.f.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
