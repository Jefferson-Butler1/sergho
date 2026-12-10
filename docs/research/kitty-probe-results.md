
## run at unix 1788496091

- XTVERSION: tmux 3.7c
- Inside tmux. Graphics-tier checks need a bare Ghostty window. Aborting.

## run at unix 1788496133

- XTVERSION: ghostty 1.3.1-arch2
- Cell px: Some((20, 10)) (h,w); cells: Some((43, 142)) (rows,cols); text area px: Some((860, 1420)) (h,w)
- Kitty graphics probe: OK; raw: ESC_Gi=31;OKESC\ESC[?62;22;52c
- Test image: 140x30 cells = 1400x600 px = 3.36 MB per RGBA frame
- A1  a=t over t=s updates an existing placement: YES (20 frames in 5.0s)
- B1  normal placement: 90 frames sent, 90 acked in 0.13s => 706.2 fps (2373 MB/s); our side 1.40 ms/frame
- B1  visible updates during burst: NO
- B2  U=1 placement    : 90 frames sent, 90 acked in 0.15s => 588.8 fps (1978 MB/s); our side 1.68 ms/frame
- ABORTED: aborted by user

## run at unix 1788496163

- XTVERSION: ghostty 1.3.1-arch2
- Cell px: Some((20, 10)) (h,w); cells: Some((43, 142)) (rows,cols); text area px: Some((860, 1420)) (h,w)
- Kitty graphics probe: OK; raw: ESC_Gi=31;OKESC\ESC[?62;22;52c
- Test image: 140x30 cells = 1400x600 px = 3.36 MB per RGBA frame
- A1  a=t over t=s updates an existing placement: YES (20 frames in 5.0s)
- B1  normal placement: 90 frames sent, 90 acked in 0.13s => 693.3 fps (2329 MB/s); our side 1.43 ms/frame
- ABORTED: aborted by user

## run at unix 1788496293

- XTVERSION: ghostty 1.3.1-arch2
- Cell px: Some((20, 10)) (h,w); cells: Some((43, 142)) (rows,cols); text area px: Some((860, 1420)) (h,w)
- Kitty graphics probe: OK; raw: ESC_Gi=31;OKESC\ESC[?62;22;52c
- Test image: 140x30 cells = 1400x600 px = 3.36 MB per RGBA frame
- A1  a=t over t=s updates an existing placement: YES (24 frames in 12.1s)
- B1  normal placement: 90 frames sent, 90 acked in 0.13s => 689.5 fps (2317 MB/s); our side 1.44 ms/frame
- B1  still animating after burst: NO
- B2  U=1 placement    : 90 frames sent, 90 acked in 0.15s => 606.1 fps (2036 MB/s); our side 1.63 ms/frame
- B2  U=1 rendered correctly and animated: YES
- U=1 throughput relative to normal placement: 0.88x

## run at unix 1788496628

- XTVERSION: ghostty 1.3.1-arch2
- Cell px: Some((20, 10)) (h,w); cells: Some((43, 142)) (rows,cols); text area px: Some((860, 1420)) (h,w)
- Kitty graphics probe: OK; raw: ESC_Gi=31;OKESC\ESC[?62;22;52c
- Test image: 140x30 cells = 1400x600 px = 3.36 MB per RGBA frame
- A1  a=t over t=s updates an existing placement: YES (24 frames in 12.1s)
- B1  normal placement, burst: 90 frames sent, 90 acked in 0.14s => 664.0 fps (2231 MB/s); our side 1.49 ms/frame
- B1  normal placement after burst: FROZEN (image visible, not updating)
- B1r normal placement after re-placing: VANISHED (image gone)
- B3  120 frames at 10 fps (16.6s), normal placement: ANIMATING
- B4  transmit+place per frame, burst: 90 frames sent, 90 acked in 0.15s => 618.3 fps (2077 MB/s); our side 1.61 ms/frame
- B4  transmit+place per frame after burst: ANIMATING
- B2  U=1 placement, burst: 90 frames sent, 90 acked in 0.15s => 614.2 fps (2064 MB/s); our side 1.60 ms/frame
- B2  U=1 placement after burst: ANIMATING
- U=1 throughput relative to normal placement: 0.92x
