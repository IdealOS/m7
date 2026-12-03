# A 12-slide 16:9 deck (titles, bullets, a photo, shapes) for Spike H, made with
# python-pptx and turned into a PDF by LibreOffice: tools/spike-pdf-corpus calls it.
# Usage: python3 slides.py OUT.pptx PHOTO.png
import sys
from pptx import Presentation
from pptx.util import Inches, Pt
from pptx.dml.color import RGBColor
from pptx.enum.shapes import MSO_SHAPE
p = Presentation(); p.slide_width = Inches(13.333); p.slide_height = Inches(7.5)
img = sys.argv[2]
for i in range(12):
    s = p.slides.add_slide(p.slide_layouts[1 if i % 3 else 5])
    s.shapes.title.text = f"Quarter {i+1}: what changed and why it matters"
    if i % 3:
        tf = s.placeholders[1].text_frame
        for j in range(5):
            para = tf.add_paragraph() if j else tf.paragraphs[0]
            para.text = f"Point {j+1}: revenue, latency and retention moved by {3*j+i}% over the period"
    else:
        s.shapes.add_picture(img, Inches(1), Inches(1.6), height=Inches(5.4))
    for k in range(6):
        sh = s.shapes.add_shape(MSO_SHAPE.ROUNDED_RECTANGLE, Inches(9 + (k % 3) * 1.3), Inches(4.5 + (k // 3) * 1.3), Inches(1.1), Inches(1.1))
        sh.fill.solid(); sh.fill.fore_color.rgb = RGBColor(40 * k, 120, 200 - 30 * k)
p.save(sys.argv[1])
