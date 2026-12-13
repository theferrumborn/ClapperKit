# Native perspective grid fixture

`scene.json` and `config.json` exercise the bounded `prepare-perspective-grid`
CLI helper, which emits an ordinary scene containing native 3D mesh strips and
camera/object animation. Run it with an output path beside the source scene:

```sh
rve prepare-perspective-grid scene.json --config config.json --output prepared.json
rve preview prepared.json --frame 0 --output frame0.png --no-cache --backend cpu
rve preview prepared.json --frame 29 --output frame29.png --no-cache --backend cpu
```

An uncached 128×96 CPU check on the checked-in fixture changed 358 pixels from
the empty base scene at frame 0 and 820 pixels between frames 0 and 29. This is
only an execution/motion smoke check; it is not a visual-quality approval,
general performance measurement, or CPU/GPU equivalence claim.
