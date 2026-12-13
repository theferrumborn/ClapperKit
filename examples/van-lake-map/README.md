# Van Gölü ve doğu kıyısı

A five-second, north-up locator map shows how to move closer to the eastern shore while retaining a familiar feature. At 24 fps the camera holds the whole lake through frame 24, moves and zooms through frame 96, then holds the detail through frame 119. Change the camera tracks on the map composition to adjust the move. The title and legend live on the root timeline, outside that camera.

The shoreline in `shore.svg` uses the 272 exterior vertices of the Lake Van polygon in [Natural Earth 1:10m lakes, pinned revision](https://github.com/nvkelso/natural-earth-vector/blob/ace5fed0eaf3c6c03c951e75b439ba8fffbc218e/geojson/ne_10m_lakes.geojson). Natural Earth publishes its data in the [public domain](https://www.naturalearthdata.com/about/terms-of-use/). The Erçek symbol uses the place-name point at 43.573559° E, 38.669292° N, entry 51705 in the [Turkish national gazetteer](https://www.harita.gov.tr/uploads/files/products/turkiye-ve-cevresi-cografi-ad-dizini-ingilizce-pdf-107.pdf). The legend distinguishes a water polygon from a named location. [NASA's orbital photograph](https://www.nasa.gov/image-article/van-lake-and-ercek-lake-in-turkey/) provides a visual cross-reference for the relative positions.

Both data sources use the same local map conversion. For longitude and latitude in degrees, x = 102 + (longitude − 42.3) × 570 × cos(38.65°), and y = 86 + (39 − latitude) × 570. SVG coordinates are rounded to hundredths of a pixel. The grid spacing is a quarter of a degree. This generalized contemporary base can orient viewers in a historical sequence. Period shorelines, routes and boundaries require their own dated sources. The sample carries no historical event overlays.

```sh
rve validate examples/van-lake-map/scene.json
rve preview-sheet examples/van-lake-map/scene.json --frame 0 --frame 60 --frame 119 --columns 1 --output lake-views.png
rve render examples/van-lake-map/scene.json --output lake-map.mp4
```
