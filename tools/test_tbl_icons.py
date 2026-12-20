"""Verify artist-source identity, size routing and native icon container payloads."""
import io
from pathlib import Path
import struct
import unittest
from PIL import Image
ROOT = Path(__file__).resolve().parents[1]
ART = ROOT / 'crates/gpui-app/assets/logo'
SIZES = [16,20,24,32,40,48,64,96,128,256,512,1024]

class IconTests(unittest.TestCase):
    def test_pngs_are_direct_artist_source_resizes(self):
        full = Image.open(ART/'source.png').convert('RGBA')
        small = Image.open(ART/'small-source.png').convert('RGBA')
        crop = small.crop(small.getchannel('A').getbbox())
        side = max(crop.size)
        square = Image.new('RGBA',(side,side))
        square.paste(crop,((side-crop.width)//2,(side-crop.height)//2))
        for n in SIZES:
            with self.subTest(size=n):
                master = square if n<=48 else full
                expected = master if master.size==(n,n) else master.resize((n,n),Image.Resampling.LANCZOS)
                actual = Image.open(ART/f'tbl-{n}.png').convert('RGBA')
                self.assertEqual(actual.size,(n,n))
                self.assertEqual(actual.tobytes(),expected.tobytes())
                self.assertEqual((ART/f'linux/hicolor/{n}x{n}/apps/dev.dylan.TheBoysLauncher.png').read_bytes(),(ART/f'tbl-{n}.png').read_bytes())
    def test_ico_entries_use_exact_size_exports(self):
        raw = (ART/'tbl.ico').read_bytes()
        reserved, kind, count = struct.unpack_from('<HHH',raw)
        self.assertEqual((reserved,kind,count),(0,1,10))
        for index,n in enumerate([16,20,24,32,40,48,64,96,128,256]):
            w,h,_,_,planes,bits,length,offset = struct.unpack_from('<BBBBHHII',raw,6+16*index)
            self.assertEqual((w or 256,h or 256,planes,bits),(n,n,1,32))
            self.assertEqual(raw[offset:offset+length],(ART/f'tbl-{n}.png').read_bytes())
    def test_icns_entries_use_exact_size_exports(self):
        raw = (ART/'tbl.icns').read_bytes()
        self.assertEqual(raw[:4],b'icns')
        self.assertEqual(struct.unpack_from('>I',raw,4)[0],len(raw))
        offset=8; count=0
        while offset<len(raw):
            length=struct.unpack_from('>I',raw,offset+4)[0]
            data=raw[offset+8:offset+length]
            n=Image.open(io.BytesIO(data)).width
            self.assertEqual(data,(ART/f'tbl-{n}.png').read_bytes())
            offset+=length;count+=1
        self.assertEqual(count,11)
        self.assertEqual(offset,len(raw))

if __name__=='__main__':unittest.main()
