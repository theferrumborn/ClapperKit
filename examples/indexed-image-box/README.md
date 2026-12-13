# Indexed PNG placement with a cycling palette

The source is a 32×32 original indexed rover image from the independently
authored [pixel workshop](../pixel-workshop/README.md). The scene deliberately
starts with a stretched destination. Fit it into a 60×40 owner-local rectangle:

```sh
rve fit-image-box examples/indexed-image-box/scene.json --layer sprite --x 10 --y 10 --width 60 --height 40 --output examples/indexed-image-box/fitted.scene.json
```

The expected fitted rectangle is `[20,10,40,40]`. The output retains the
indexed image and its four-entry embedded palette cycle; geometry is static.
The command refuses an existing output. See [image fitting](../../docs/IMAGE_BOX.md)
for captured-input and shared-composition behavior. This example does not
claim perceptual quality or acceptance of animated geometry fitting.

The input scene was validated and both frames previewed on CPU with the older
CLI binary captured in the raster comparison.
Both contain 19 nontransparent pixels and differ at 11 pixel positions. Their
images and receipts are retained under `artifacts/indexed-image-box-example-v1/`
on the selected work volume. A separate current working-tree CLI check
executed the fitting command and compared two CPU previews after placement.
