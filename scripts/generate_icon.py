import os
import math
from PIL import Image, ImageDraw

def create_twinaudio_icon(output_ico_path: str, output_png_path: str):
    size = 512
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Rounded dark background with subtle gradient-like border
    margin = 16
    radius = 112
    draw.rounded_rectangle(
        [margin, margin, size - margin, size - margin],
        radius=radius,
        fill=(18, 22, 34, 255),
        outline=(56, 189, 248, 220),
        width=10
    )

    # Inner glow ring
    draw.rounded_rectangle(
        [margin + 14, margin + 14, size - margin - 14, size - margin - 14],
        radius=radius - 12,
        outline=(139, 92, 246, 90),
        width=4
    )

    # Draw twin overlapping headphone arcs (Cyan left/back, Violet/Blue right/front)
    # Left headphone (Cyan #38BDF8)
    cx1, cy1 = 205, 255
    r1 = 105
    draw.arc(
        [cx1 - r1, cy1 - r1, cx1 + r1, cy1 + r1],
        start=180, end=360,
        fill=(56, 189, 248, 255),
        width=22
    )
    # Left earcups
    draw.rounded_rectangle([cx1 - r1 - 14, cy1 - 12, cx1 - r1 + 26, cy1 + 66], radius=16, fill=(56, 189, 248, 255))
    draw.rounded_rectangle([cx1 + r1 - 26, cy1 - 12, cx1 + r1 + 14, cy1 + 66], radius=16, fill=(56, 189, 248, 255))

    # Right headphone (Purple/Indigo #A78BFA)
    cx2, cy2 = 307, 275
    r2 = 105
    draw.arc(
        [cx2 - r2, cy2 - r2, cx2 + r2, cy2 + r2],
        start=180, end=360,
        fill=(167, 139, 250, 255),
        width=22
    )
    # Right earcups
    draw.rounded_rectangle([cx2 - r2 - 14, cy2 - 12, cx2 - r2 + 26, cy2 + 66], radius=16, fill=(167, 139, 250, 255))
    draw.rounded_rectangle([cx2 + r2 - 26, cy2 - 12, cx2 + r2 + 14, cy2 + 66], radius=16, fill=(167, 139, 250, 255))

    # Center sync wave bars at bottom
    bar_x_positions = [216, 236, 256, 276, 296]
    bar_heights = [22, 42, 60, 42, 22]
    base_y = 408
    for x, h in zip(bar_x_positions, bar_heights):
        draw.rounded_rectangle(
            [x - 5, base_y - h, x + 5, base_y],
            radius=5,
            fill=(52, 211, 153, 255)
        )

    os.makedirs(os.path.dirname(output_ico_path), exist_ok=True)
    os.makedirs(os.path.dirname(output_png_path), exist_ok=True)

    img.save(output_png_path, format="PNG")
    img.save(
        output_ico_path,
        format="ICO",
        sizes=[(256, 256), (128, 128), (64, 64), (48, 48), (32, 32), (16, 16)]
    )
    print(f"Generated {output_ico_path} and {output_png_path}")

if __name__ == "__main__":
    base = r"C:\Users\Dorp\.gemini\antigravity\scratch\TwinAudio"
    create_twinaudio_icon(
        os.path.join(base, "src", "TwinAudio", "Assets", "TwinAudio.ico"),
        os.path.join(base, "docs", "screenshots", "twinaudio-logo.png")
    )
