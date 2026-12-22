// Prints the words on a picture and where they are (0-100% across and down).
//   swift scripts/read-screenshot.swift picture.png
import Foundation
import Vision

let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
let picture = URL(fileURLWithPath: CommandLine.arguments[1])
try VNImageRequestHandler(url: picture).perform([request])
for found in request.results ?? [] {
    guard let words = found.topCandidates(1).first?.string else { continue }
    let box = found.boundingBox
    let across = Int((box.minX * 100).rounded())
    let down = Int(((1 - box.maxY) * 100).rounded())
    print("\(across)\t\(down)\t\(words)")
}
