"""Fine tune a small two-stage MobileNetV3 feature extractor for matching boxes.

Usage: python train.py model.safetensors pairs.npz out.rosmoext
pairs.npz contains train and test uint8 RGB arrays of shape N x K x 17 x 17 x 3.
Each group has a reference, a positive from another frame, then distractors.
"""
import hashlib
import json
from pathlib import Path
import sys

import numpy as np
from safetensors.torch import load_file
import torch
from torch import nn
from torch.nn import functional as F

torch.manual_seed(42)
torch.set_num_threads(4)
source, samples, dest = sys.argv[1:]
digest = hashlib.sha256(Path(source).read_bytes()).hexdigest()
if digest != '2e3f6937afd4b3704450518a2710168775d6c70ebfb7a0e9aaf06200c6fbe0c4':
    raise ValueError('Expected timm/mobilenetv3_small_050.lamb_in1k')
w = load_file(source)
net = nn.Sequential(
    nn.Conv2d(3, 16, 3, 2, 1, bias=False), nn.BatchNorm2d(16), nn.Hardswish(),
    nn.Conv2d(16, 16, 3, 2, 1, groups=16, bias=False), nn.BatchNorm2d(16),
    nn.ReLU(), nn.Flatten(), nn.Linear(400, 24),
)
for i, key in [(0, 'conv_stem'), (1, 'bn1'), (3, 'blocks.0.0.conv_dw'), (4, 'blocks.0.0.bn1')]:
    net[i].load_state_dict({k: w[key + '.' + k] for k in net[i].state_dict()})
data = np.load(samples, allow_pickle=False)
def inputs(split):
    rgb = torch.tensor(data[split], dtype=torch.float32).permute(0,1,4,2,3) / 255.
    return (rgb - torch.tensor([.485,.456,.406])[:,None,None]) / torch.tensor([.229,.224,.225])[:,None,None]

train, test = inputs('train'), inputs('test')
def score(x):
    y = F.normalize(net(x.flatten(0,1))).view(*x.shape[:2], -1)
    return (y[:,0:1] * y[:,1:]).sum(-1)

def report(tag):
    net.eval()
    with torch.no_grad():
        s = score(test)
        print(tag, 'top1', (s.argmax(1)==0).sum().item(), '/', len(s),
              'mean match', s[:,0].mean().item(), 'negative', s[:,1:].mean().item())
    net.train()

report('before')
opt = torch.optim.AdamW([{'params': net[:6].parameters(), 'lr': 0.0007},
                         {'params': net[7].parameters(), 'lr': 0.0025}])
for epoch in range(12):
    for batch in torch.randperm(len(train)).split(48):
        x = train[batch]
        if torch.rand(()) < .5:
            x = x.flip(-1)
        x = x + torch.randn(*x.shape[:2],1,1,1) * .18 + torch.randn_like(x)*.04
        s = score(x)
        loss = F.cross_entropy(7*s, torch.zeros(len(x), dtype=torch.long))
        loss += .35 * (1-s[:,0]).mean() + .25 * F.relu(s[:,1:]-.2).mean()
        opt.zero_grad()
        loss.backward()
        opt.step()
report('after')
net.eval()
weights = []
for layer in [nn.utils.fuse_conv_bn_eval(net[0],net[1]),
              nn.utils.fuse_conv_bn_eval(net[3],net[4]), net[7]]:
    for tensor in (layer.weight,layer.bias):
        weights.extend(tensor.detach().flatten().tolist())
# A portable little-endian payload. The host supplies the fixed architecture.
payload = np.asarray(weights, dtype='<f4').tobytes()
header = {'api':1, 'capability':'tracking.embedding.v1','name':'Snow Match',
          'license':'Apache-2.0','base':'timm/mobilenetv3_small_050.lamb_in1k',
          'sha256':hashlib.sha256(payload).hexdigest(),'bytes':len(payload)}
Path(dest).write_bytes(json.dumps(header).encode() + b'\n' + payload)
print('golden', F.normalize(net(torch.zeros(1,3,17,17))).detach()[0,:5].tolist())
