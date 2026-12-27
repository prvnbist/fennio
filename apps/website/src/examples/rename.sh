fennio checkpoint create
fennio grep getUser src --block
fennio replace getUser fetchUser src
fennio replace getUser fetchUser src --apply
fennio run --timeout 120 -- npm test
fennio undo
