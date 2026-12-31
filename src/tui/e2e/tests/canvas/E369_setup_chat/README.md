# E369 `setup_chat` — a chat sets itself up in its own conversation

The shipped tree, a real Chrome on the shipped canvas page, and a stub model server. The chat is `lead`: its record names the setup backend (`setup_aibackend_id`) and no provider. The person presses buttons and types in the question's own field; every line is an ordinary message or question of the chat view.

First time:

1. `lead` speaks first: it has no AI yet, and asks who sets it up, with three buttons.
2. A message in the chat's own input changes nothing: the chat says where the answer goes, the question stays open.
   Then "Expose MCP" (2a): one MCP agent is there and the chat shows the command that connects to it; the next answer takes it away.
3. "I do it here", then provider, address (typed) and key: each is the next question.
4. "Show its models" lists what the server itself names; `lead` still runs on none.
5. The summary names what was picked. "Apply" makes the provider, sends the server one request, puts `lead` on it and says that the model answered.
6. The same chat answers the person, on the model and server that were picked.

Coming back:

7. `/setup` typed in the chat says that it is already set up; "Go back" changes nothing and the model answers again. The `setup` button brings the same question, beside what there is now.
8. "Settings", "Temperature", 0.5, "Apply": the provider's record holds it, the next request carries it, nothing else changed and no agent was made.
9. After a reload the chat stands as it was.

10. No error on the page.

A key:

11. "Key", "It needs a key": the chat asks where the key is to be kept, with one button for each key store. The command it then shows is run in a shell, with the key typed. After "Apply" the server gets the key; it stands in the file of the picked store, in no other, and not in the chat. The second store, the keychain one of a new installation, keeps its keys in a file in this test: no test uses the keychain of the computer it runs on.

Pictures of each step (`<step>-dark.png`, `<step>-day.png`) are written beside the run's other files.
