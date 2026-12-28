"""Optional: rebuild the original product illustrations and icons (Pillow, librsvg)."""
from pathlib import Path
import io
import subprocess
from PIL import Image, ImageFilter, ImageDraw

root = Path(__file__).resolve().parents[1] / 'assets'
def render(data, width):
    png = subprocess.check_output(['rsvg-convert', '-w', str(width)], input=data)
    return Image.open(io.BytesIO(png)).convert('RGBA')

icon = render((root / 'icon.svg').read_bytes(), 1024)
icon.save(root / 'icon.icns')
icon.resize((256, 256), Image.Resampling.LANCZOS).save(root / 'icon.png')
icon.save(root / 'icon.ico', sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])
template = (root / 'products.svg').read_text().split('</svg>')[0]
products = {}
for name in ['serum', 'cream', 'lotion', 'perfume', 'box', 'set']:
    text = template + f'<use href="#{name}"/></svg>'
    image = render(text.encode(), 1200 if name not in ['perfume','set'] else 2100)
    product = image.crop(image.getbbox())
    image.save(root / (name+'.png'), optimize=True)
    products[name] = product

# A fanned stack of preview cards above the empty catalog's drop target.
hero = Image.new('RGBA', (1380, 718))
for name, x, y, rot, color in [('cream',345,387,13,'#ffe4d9'),
                              ('lotion',1035,387,-13,'#d1e7de'),
                              ('perfume',690,335,0,'#f8ecd5')]:
    card = Image.new('RGBA',(486,560))
    drawer=ImageDraw.Draw(card)
    drawer.rounded_rectangle((0,0,485,559),36,'white')
    drawer.rounded_rectangle((14,14,471,545),25,color)
    photo=products[name].copy()
    photo.thumbnail((335,411),Image.Resampling.LANCZOS)
    off=((card.width-photo.width)//2,(card.height-photo.height)//2)
    shadow=Image.new('RGBA',card.size)
    ImageDraw.Draw(shadow).ellipse((off[0]-20,off[1]+photo.height-14,off[0]+photo.width+20,off[1]+photo.height+20),fill='#28180e50')
    card.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(17)))
    card.alpha_composite(photo,off)
    if rot==0:
        for i in [-1,1]:
            for j in [-1,1]:
                u,v=243+193*i,280+245*j
                drawer.line([(u-i*38,v),(u,v),(u,v-j*38)],fill='#126755',width=7,joint='curve')
    card=card.rotate(rot,Image.Resampling.BICUBIC,expand=True)
    layer=Image.new('RGBA',hero.size)
    layer.alpha_composite(card,(x-card.width//2,y-card.height//2))
    shadow=Image.new('RGBA',hero.size,'#253c38')
    shadow.putalpha(layer.getchannel('A').filter(ImageFilter.GaussianBlur(24)).point(lambda k:k*.17))
    hero.alpha_composite(shadow,(0,12))
    hero.alpha_composite(layer)
hero.resize((920,479),Image.Resampling.LANCZOS).save(root/'welcome.png',optimize=True)
