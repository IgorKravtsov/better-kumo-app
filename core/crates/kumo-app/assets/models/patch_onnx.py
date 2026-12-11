"""Replaces the two ops tf2onnx leaves unconverted in MediaPipe's selfie segmenter (see README.md).

    python patch_onnx.py landscape.onnx selfie_segmenter_landscape.onnx
"""

import sys

import numpy as np
import onnx
from onnx import helper, numpy_helper

src, dst = sys.argv[1], sys.argv[2]
m = onnx.load(src)
g = m.graph
inits = {i.name: i for i in g.initializer}
producer = {o: n for n in g.node for o in n.output}
nodes, dropped, transposed = [], set(), 0
for n in g.node:
    if n.op_type == "HardSwish":
        x, y = n.input[0], n.output[0]
        nodes.append(helper.make_node("HardSigmoid", [x], [y + "_hsig"], alpha=1 / 6, beta=0.5))
        nodes.append(helper.make_node("Mul", [x, y + "_hsig"], [y]))
    elif n.op_type == "TFL_Convolution2DTransposeBias":
        # tf2onnx feeds it NHWC through a Transpose of the NCHW tensor; ConvTranspose takes that
        # NCHW tensor directly.
        nhwc = producer[n.input[0]]
        assert nhwc.op_type == "Transpose" and list(nhwc.attribute[0].ints) == [0, 2, 3, 1]
        dropped.add(nhwc.output[0])
        w = numpy_helper.to_array(inits[n.input[1]]).astype(np.float32)  # OHWI
        b = numpy_helper.to_array(inits[n.input[2]]).astype(np.float32)
        assert w.shape[1:3] == (2, 2), "MediaPipe's op here: 2x2 kernel, stride 2, no padding"
        p = n.output[0]
        g.initializer.append(numpy_helper.from_array(w.transpose(3, 0, 1, 2).copy(), p + "_w"))  # IOHW
        g.initializer.append(numpy_helper.from_array(b, p + "_b"))
        nodes.append(helper.make_node("ConvTranspose", [nhwc.input[0], p + "_w", p + "_b"], [p + "_nchw"], strides=[2, 2], kernel_shape=[2, 2]))
        nodes.append(helper.make_node("Transpose", [p + "_nchw"], [p], perm=[0, 2, 3, 1]))
        transposed += 1
    else:
        nodes.append(n)
assert transposed == 1, transposed
nodes = [n for n in nodes if not (set(n.output) & dropped)]
del g.node[:]
g.node.extend(nodes)
used = {i for n in g.node for i in n.input}
keep = [i for i in g.initializer if i.name in used]
del g.initializer[:]
g.initializer.extend(keep)
ops = [o for o in m.opset_import if o.domain == ""]
del m.opset_import[:]
m.opset_import.extend(ops)
onnx.checker.check_model(m)
onnx.save(m, dst)
