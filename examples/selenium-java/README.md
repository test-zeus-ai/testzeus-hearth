# Selenium with JUnit (Java, Maven)

Runs one test in Chrome and in Firefox through the farm's `/wd/hub`.

```bash
export HEARTH_URL=http://localhost:8080 HEARTH_KEY=hth_...
mvn test
```

Needs Java 17 or newer and Maven. The key goes as the basic-auth password through Selenium's
`ClientConfig`; the read timeout is raised to 3 minutes so a session can wait in the farm's queue.
